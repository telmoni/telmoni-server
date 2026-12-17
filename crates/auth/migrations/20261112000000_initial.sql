-- Telmoni's schema: people and their sessions, workspaces and who belongs
-- to them, invitations, the audit log, the assistant's conversations, and
-- the memories and evaluations machines share, under row-level security.
--
-- One file until 0.1.0: a change edits the table where it is created here.
--
-- How row-level security works. The server runs every query in a transaction
-- that first does
--   SET LOCAL ROLE telmoni_app;
--   SELECT set_config('app.person_id', '<uuid>', true);
-- `telmoni_app` owns no table and cannot bypass RLS, so the policies below
-- apply to it. The migrations run as the tables' owner, whom RLS does not
-- bind (no FORCE), and the SECURITY DEFINER helpers run as that owner too:
-- that is how a policy on workspace_members can ask about membership
-- without recursing into itself.

DO $$
BEGIN
    IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname = 'telmoni_app') THEN
        -- No LOGIN here: a deployment (or `cargo xtask db`) gives it one, with
        -- a password that does not belong in a migration.
        BEGIN
            CREATE ROLE telmoni_app NOLOGIN NOSUPERUSER NOBYPASSRLS NOCREATEDB NOCREATEROLE;
        EXCEPTION WHEN duplicate_object OR unique_violation THEN
            -- Roles are cluster-wide; another database may be migrating too.
            NULL;
        END;
    END IF;
END
$$;

-- A workspace's roles, `telmoni_types::Role` name for name (a test holds
-- them together). The owner is whoever founded it, so every table that hands
-- out a role refuses 'owner'.
CREATE DOMAIN workspace_role AS text CHECK (VALUE IN ('owner', 'admin', 'member'));

-- ── sign-in: people, sessions, sign-ins in flight ───────────────────────────

-- A person is whoever the identity provider says they are: the (issuer,
-- subject) pair is the identity, and the email is only a label that may change.
-- `display_name` is the name they chose here, shown in place of the
-- provider's `name`; `email_verified` is whether the provider vouched for the
-- email, which an invitation addressed to it relies on. Sign-in finds and
-- writes people before anybody is acting, through `app.*` functions below.
CREATE TABLE persons (
    id                      uuid PRIMARY KEY,
    issuer                  text        NOT NULL,
    subject                 text        NOT NULL,
    email                   text,
    name                    text,
    created_at              timestamptz NOT NULL DEFAULT now(),
    last_sign_in_at         timestamptz NOT NULL DEFAULT now(),
    display_name            text
                            CHECK (display_name IS NULL OR length(btrim(display_name)) BETWEEN 1 AND 80),
    -- The workspace a sign-in opens in, when they chose one; its foreign
    -- key follows workspaces.
    home_workspace_id       uuid,
    email_verified          boolean     NOT NULL DEFAULT false,
    UNIQUE (issuer, subject)
);
-- One account per address: sign-in reads it by address on every visit, and
-- refuses an address another account holds.
CREATE UNIQUE INDEX persons_email_idx ON persons (lower(email));
CREATE INDEX persons_home_workspace_idx ON persons (home_workspace_id)
    WHERE home_workspace_id IS NOT NULL;

-- A session: a browser's, whose cookie holds its token, or the CLI's, whose
-- token a code approved on the device page handed it. Only the SHA-256 of
-- the token is stored, so a leaked database cannot be replayed as a login,
-- and each kind is taken only by its own check (`app.session`,
-- `app.cli_session`). `provider_session` is the identity provider's own
-- session behind a browser's, when signing out must end it too; NULL for a
-- provider with nothing to end.
CREATE TABLE sessions (
    token_hash       bytea       PRIMARY KEY,
    person_id        uuid        NOT NULL REFERENCES persons (id) ON DELETE CASCADE,
    created_at       timestamptz NOT NULL DEFAULT now(),
    expires_at       timestamptz NOT NULL,
    provider_session text,
    -- The browser or the CLI, for the list of active sessions; cut to 400
    -- characters as it is stored, by whichever way the session began.
    user_agent       text        CHECK (char_length(user_agent) <= 400),
    kind             text        NOT NULL DEFAULT 'browser' CHECK (kind IN ('browser', 'cli')),
    -- One registration per CLI sign-in. It expires and is revoked with this row.
    machine_id       uuid        UNIQUE,
    machine_name     text        CHECK (length(machine_name) BETWEEN 1 AND 80),
    -- Touched at most once a minute as it is used (`app.live_session`).
    last_active_at   timestamptz NOT NULL DEFAULT now(),
    -- A trusted proxy's place name for where it began, cleaned; never an address.
    location         text        CHECK (location IS NULL OR length(location) BETWEEN 1 AND 80),
    CHECK ((kind = 'cli') = (machine_id IS NOT NULL)),
    CHECK (machine_name IS NULL OR kind = 'cli'),
    CHECK (kind = 'browser' OR provider_session IS NULL)
);
CREATE INDEX sessions_person_idx  ON sessions (person_id);
CREATE INDEX sessions_expires_idx ON sessions (expires_at);

-- A sign-in in flight: what the callback must find to finish it. One-time,
-- short-lived, deleted when used. Only the sign-in helpers can access it.
-- Where the person was going is not here: it can hold an invitation's token,
-- so it stays in the browser's cookie.
CREATE TABLE login_attempts (
    state         text        PRIMARY KEY,
    nonce         text        NOT NULL,
    pkce_verifier text        NOT NULL,
    expires_at    timestamptz NOT NULL
);
CREATE INDEX login_attempts_expires_idx ON login_attempts (expires_at);

-- A common, unpredictable mapping across replicas. A window keeps only its
-- bucket and the attempts that took a place, never an address or its hash.
CREATE TABLE sign_in_salt (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    salt uuid NOT NULL DEFAULT gen_random_uuid()
);
CREATE TABLE sign_in_windows (
    step text NOT NULL CHECK (step IN ('start', 'callback', 'device')),
    bucket integer NOT NULL CHECK (bucket BETWEEN 0 AND 4999),
    attempts timestamptz[] NOT NULL DEFAULT '{}',
    PRIMARY KEY (step, bucket)
);
ALTER TABLE sign_in_salt ENABLE ROW LEVEL SECURITY;
ALTER TABLE sign_in_windows ENABLE ROW LEVEL SECURITY;

-- A CLI's sign-in in flight (RFC 8628): the CLI polls with its device code,
-- of which only the SHA-256 is stored, and a person signed in here approves
-- or denies it by its user code on the device page. Ten minutes long; the
-- poll that finds it answered deletes it. Only the sign-in helpers can
-- access it.
CREATE TABLE device_authorizations (
    device_code_hash bytea       PRIMARY KEY CHECK (octet_length(device_code_hash) = 32),
    -- Unique while it lasts: starting one first forgets those expired.
    user_code        text        NOT NULL UNIQUE CHECK (user_code ~ '^[BCDFGHJKLMNPQRSTVWXZ]{8}$'),
    -- The client that asked, for the device page and the session it becomes:
    -- as long as a session's may be.
    user_agent       text        CHECK (char_length(user_agent) <= 400),
    created_at       timestamptz NOT NULL DEFAULT now(),
    expires_at       timestamptz NOT NULL,
    -- Seconds between polls: each poll sooner adds five (§3.5), up to a minute.
    poll_interval    integer     NOT NULL DEFAULT 5,
    polled_at        timestamptz,
    state            text        NOT NULL DEFAULT 'pending'
                     CHECK (state IN ('pending', 'approved', 'denied')),
    -- Whom its session signs in.
    approved_by      uuid        REFERENCES persons (id) ON DELETE CASCADE,
    machine_name     text        CHECK (length(machine_name) BETWEEN 1 AND 80),
    CHECK (machine_name IS NULL OR state = 'approved'),
    CHECK ((state = 'approved') = (approved_by IS NOT NULL))
);
CREATE INDEX device_authorizations_expires_idx ON device_authorizations (expires_at);

-- Codes a person typed on the device page that named no sign-in waiting:
-- past ten in ten minutes, the page takes no more (RFC 8628 §5.1).
CREATE TABLE device_code_misses (
    person_id uuid        NOT NULL REFERENCES persons (id) ON DELETE CASCADE,
    missed_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
CREATE INDEX device_code_misses_person_idx ON device_code_misses (person_id, missed_at);

-- The code mailed to confirm deleting an account: only the SHA-256 of the
-- person's id and the code is kept, for fifteen minutes. A new one replaces
-- it at most once a minute; ten wrong codes in a day stop the tries until
-- the day is out, counted from the first.
CREATE TABLE deletion_codes (
    person_id   uuid        PRIMARY KEY REFERENCES persons (id) ON DELETE CASCADE,
    code_hash   bytea       NOT NULL CHECK (octet_length(code_hash) = 32),
    sent_at     timestamptz NOT NULL DEFAULT now(),
    expires_at  timestamptz NOT NULL,
    misses      integer     NOT NULL DEFAULT 0 CHECK (misses BETWEEN 0 AND 10),
    counting_at timestamptz NOT NULL DEFAULT now()
);

-- Workspace creation can be closed while accounts and invitations remain available.
CREATE TABLE feature_flags (
    id         bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    key        text NOT NULL CHECK (key = 'signup'),
    enabled    boolean NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);
GRANT SELECT ON feature_flags TO telmoni_app;

-- sqlx's migration log, made before this file runs. The app reads it when it
-- starts, to refuse a database this build's migrations did not make.
GRANT SELECT (version, checksum, success) ON _sqlx_migrations TO telmoni_app;

-- ── workspaces and members ──────────────────────────────────────────────────

-- A workspace: what an account holds, where content is kept and whom it is
-- shared with. `is_default` marks the one made with its founder's account:
-- at most one a person, renamed freely, deleted only with them.
CREATE TABLE workspaces (
    memory_generation uuid,
    id         uuid PRIMARY KEY,
    name       text        NOT NULL CHECK (length(btrim(name)) BETWEEN 1 AND 80),
    created_by uuid        NOT NULL REFERENCES persons (id) ON DELETE CASCADE,
    created_at timestamptz NOT NULL DEFAULT now(),
    is_default boolean     NOT NULL DEFAULT false,
    -- The form that founded it, so a replay founds nothing more.
    request_id uuid,
    UNIQUE (created_by, request_id)
);
CREATE UNIQUE INDEX workspaces_one_default ON workspaces (created_by) WHERE is_default;

ALTER TABLE persons ADD FOREIGN KEY (home_workspace_id)
    REFERENCES workspaces (id) ON DELETE SET NULL;

CREATE TABLE workspace_members (
    workspace_id    uuid        NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    person_id       uuid        NOT NULL REFERENCES persons (id) ON DELETE CASCADE,
    role            workspace_role NOT NULL,
    created_at      timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (workspace_id, person_id)
);
CREATE INDEX workspace_members_person_idx ON workspace_members (person_id);
-- At most one owner per workspace, enforced where it cannot be forgotten.
-- The owner is whoever founded it, for as long as the workspace lasts: no
-- path moves or removes one but the deletion of the workspace with them.
CREATE UNIQUE INDEX workspace_members_one_owner
    ON workspace_members (workspace_id) WHERE role = 'owner';

-- Unread changes belong to the recipient and end when their membership does.
CREATE TABLE role_changes (
    id              uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    workspace_id    uuid NOT NULL,
    person_id       uuid NOT NULL,
    old_role        workspace_role NOT NULL CHECK (old_role <> 'owner'),
    new_role        workspace_role NOT NULL CHECK (new_role <> 'owner'),
    changed_at      timestamptz NOT NULL DEFAULT clock_timestamp(),
    CHECK (old_role <> new_role),
    FOREIGN KEY (workspace_id, person_id)
        REFERENCES workspace_members (workspace_id, person_id) ON DELETE CASCADE
);
CREATE INDEX role_changes_person_idx ON role_changes (person_id, changed_at DESC);

-- ── invitations ─────────────────────────────────────────────────────────────
-- A link an owner or admin makes, which lets whoever opens it (and signs in)
-- join as the role it names. Single-use, expiring; only the token's SHA-256 is
-- stored, as for sessions. One sent to an address also waits in that
-- person's account, to accept there when the provider vouches for the address.
CREATE TABLE invites (
    id              uuid PRIMARY KEY,
    workspace_id    uuid        NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    token_hash      bytea       NOT NULL UNIQUE,
    role            workspace_role NOT NULL CHECK (role <> 'owner'),
    created_by      uuid        REFERENCES persons (id) ON DELETE SET NULL,
    created_at      timestamptz NOT NULL DEFAULT now(),
    expires_at      timestamptz NOT NULL,
    accepted_by     uuid        REFERENCES persons (id) ON DELETE SET NULL,
    accepted_at     timestamptz,
    email           text
                    CHECK (email IS NULL OR (length(email) BETWEEN 3 AND 254 AND email LIKE '%_@_%'))
);
CREATE INDEX invites_workspace_idx ON invites (workspace_id);
CREATE INDEX invites_open_email_idx ON invites (lower(email))
    WHERE email IS NOT NULL AND accepted_at IS NULL;
CREATE INDEX invites_settled_idx ON invites (coalesce(accepted_at, expires_at));

-- Admission survives revocation, so recreating a link cannot reset its allowance.
CREATE TABLE invitation_usage (
    request_id uuid NOT NULL,
    sender uuid NOT NULL,
    workspace_id uuid NOT NULL,
    role workspace_role NOT NULL CHECK (role <> 'owner'),
    recipient_hash bytea,
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (sender, request_id)
);
CREATE INDEX invitation_usage_sender ON invitation_usage(sender, created_at);
CREATE INDEX invitation_usage_recipient ON invitation_usage(recipient_hash, created_at);

-- ── the audit log ───────────────────────────────────────────────────────────
-- What was done in a workspace, by whom, and when, for its owner and
-- admins. A record names its actor as they were, so it reads the same after
-- a departure.
CREATE TABLE audit_events (
    id           uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    workspace_id uuid        NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    actor_id     uuid        REFERENCES persons (id) ON DELETE SET NULL,
    actor_label  text        NOT NULL,
    -- `telmoni_types::AuditAction`, name for name (a test holds them together).
    action       text        NOT NULL CHECK (action IN (
        'workspace.created', 'member.created', 'workspace.renamed',
        'member.invited', 'member.joined', 'member.role_changed',
        'member.removed', 'member.left', 'member.account_deleted', 'invite.revoked',
        'invite.declined', 'memory.created', 'memory.changed', 'memory.retired',
        'memory.accepted', 'memory.declined', 'evaluation.recorded')),
    detail       text        NOT NULL DEFAULT '',
    at           timestamptz NOT NULL DEFAULT clock_timestamp()
);
CREATE INDEX audit_events_workspace_idx ON audit_events (workspace_id, at DESC);
-- What deleting a person unlinks.
CREATE INDEX audit_events_actor_idx ON audit_events (actor_id) WHERE actor_id IS NOT NULL;

-- ── the helpers policies and the app call ───────────────────────────────────

CREATE SCHEMA app;
REVOKE ALL ON SCHEMA app FROM PUBLIC;
GRANT USAGE ON SCHEMA app TO telmoni_app;

-- Every time the app shows, as one ISO-8601 UTC instant to the second.
CREATE FUNCTION app.utc(at timestamptz) RETURNS text
    LANGUAGE sql STABLE STRICT
    AS $$ SELECT to_char(at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"') $$;

-- Who is acting: NULL when nobody is, and then every policy below says no.
CREATE FUNCTION app.person_id() RETURNS uuid
    LANGUAGE sql STABLE
    AS $$ SELECT nullif(current_setting('app.person_id', true), '')::uuid $$;

-- The acting person's role in a workspace, or NULL.
CREATE FUNCTION app.role_in(workspace uuid) RETURNS text
    LANGUAGE sql STABLE SECURITY DEFINER SET search_path = public, pg_temp
    AS $$ SELECT role FROM workspace_members WHERE workspace_id = workspace AND person_id = app.person_id() $$;

-- Whether `person` runs `workspace`: its owner or an admin. The one place SQL says
-- which roles take `can`'s owner-or-admin actions; everything below asks it.
CREATE FUNCTION app.runs(workspace uuid, person uuid) RETURNS boolean
    LANGUAGE sql STABLE SET search_path = public, pg_temp
    AS $$
        SELECT EXISTS (SELECT 1 FROM workspace_members
                       WHERE workspace_id = workspace AND person_id = person AND role IN ('owner', 'admin'))
    $$;

-- Whether the acting person runs `workspace`. Plain SQL, so a policy inlines it.
CREATE FUNCTION app.manages(workspace uuid) RETURNS boolean
    LANGUAGE sql STABLE
    AS $$ SELECT app.runs(workspace, app.person_id()) $$;

-- Every workspace the acting person runs: `workspace_id IN (SELECT
-- app.managed_workspaces())` asks once a statement rather than once a row.
CREATE FUNCTION app.managed_workspaces() RETURNS SETOF uuid
    LANGUAGE sql STABLE SECURITY DEFINER SET search_path = public, pg_temp
    AS $$
        SELECT workspace_id FROM workspace_members
        WHERE person_id = app.person_id() AND app.runs(workspace_id, person_id)
    $$;

-- What to call a person in a record: the name they chose here, else their
-- provider's, else their address. Plain SQL, so a query inlines it.
CREATE FUNCTION app.person_label(display_name text, name text, email text) RETURNS text
    LANGUAGE sql IMMUTABLE
    AS $$ SELECT coalesce(display_name, name, email, 'Someone') $$;

-- Whole hours until `at`, as an invitation's "expires in" counts them.
CREATE FUNCTION app.hours_left(at timestamptz) RETURNS bigint
    LANGUAGE sql STABLE
    AS $$ SELECT greatest(0, ceil(extract(epoch FROM at - now()) / 3600))::bigint $$;

-- Advisory-lock keys, one seed for each kind of lock, so two kinds never
-- collide and everyone serializing one thing takes the same key.
-- What one person founds and sends: founding, invitations, deleting their
-- account.
CREATE FUNCTION app.person_lock(person uuid) RETURNS bigint
    LANGUAGE sql IMMUTABLE AS $$ SELECT hashtextextended(person::text, 1) $$;
-- One sign-in at a time for an identity, and for an address.
CREATE FUNCTION app.identity_lock(iss text, sub text) RETURNS bigint
    LANGUAGE sql IMMUTABLE AS $$ SELECT hashtextextended(iss || ':' || length(sub)::text || ':' || sub, 2) $$;
CREATE FUNCTION app.address_lock(address text) RETURNS bigint
    LANGUAGE sql IMMUTABLE AS $$ SELECT hashtextextended(lower(address), 5) $$;
-- Invitations to one address, against its daily allowance.
CREATE FUNCTION app.recipient_lock(recipient bytea) RETURNS bigint
    LANGUAGE sql IMMUTABLE AS $$ SELECT hashtextextended(encode(recipient, 'hex'), 3) $$;
-- One billing action at a time for a person's account.
CREATE FUNCTION app.billing_lock(person uuid) RETURNS bigint
    LANGUAGE sql IMMUTABLE AS $$ SELECT hashtextextended(person::text, 4) $$;
-- A workspace's memberships as they end: a removal and an account's
-- deletion take it first, so each reads what the last one committed.
CREATE FUNCTION app.members_lock(workspace uuid) RETURNS bigint
    LANGUAGE sql IMMUTABLE AS $$ SELECT hashtextextended(workspace::text, 10) $$;
-- Admission to the installation's response slots and daily question allowance.
CREATE FUNCTION app.agent_questions_lock() RETURNS bigint
    LANGUAGE sql IMMUTABLE AS $$ SELECT hashtextextended('agent.questions', 6) $$;
-- What a workspace's machines share, one write at a time, so places in its
-- feed (`sync_feed`) commit in the order they were taken.
CREATE FUNCTION app.sync_lock(workspace uuid) RETURNS bigint
    LANGUAGE sql IMMUTABLE AS $$ SELECT hashtextextended(workspace::text, 7) $$;

-- True while the acting person is founding `workspace`: they created it and nobody
-- belongs to it yet. Lets the founder see the row and make themselves owner.
CREATE FUNCTION app.is_founding(workspace uuid) RETURNS boolean
    LANGUAGE sql STABLE SECURITY DEFINER SET search_path = public, pg_temp
    AS $$
        SELECT EXISTS (SELECT 1 FROM workspaces WHERE id = workspace AND created_by = app.person_id())
           AND NOT EXISTS (SELECT 1 FROM workspace_members WHERE workspace_id = workspace)
    $$;

-- Whether the caller sees any memberships of `workspace`.
CREATE FUNCTION app.has_members(workspace uuid) RETURNS boolean
    LANGUAGE sql STABLE SET search_path = public, pg_temp
    AS $$ SELECT EXISTS (SELECT 1 FROM workspace_members WHERE workspace_id = workspace) $$;

-- Whether the acting person and `person` belong to a workspace together:
-- whom they may see.
CREATE FUNCTION app.shares_workspace(person uuid) RETURNS boolean
    LANGUAGE sql STABLE SECURITY DEFINER SET search_path = public, pg_temp
    AS $$
        SELECT EXISTS (SELECT 1 FROM workspace_members mine
                       JOIN workspace_members theirs USING (workspace_id)
                       WHERE mine.person_id = app.person_id() AND theirs.person_id = person)
    $$;

-- Hold `person`'s membership of `workspace`, and the workspace, until the
-- transaction ends, so a demotion or removal waits for what it authorized;
-- whether they run it, read after the wait.
CREATE FUNCTION app.hold_manager(workspace uuid, person uuid) RETURNS boolean
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
BEGIN
    IF NOT app.is_member(workspace, person) THEN RETURN false; END IF;
    PERFORM 1 FROM workspaces WHERE id = workspace FOR KEY SHARE;
    PERFORM 1 FROM workspace_members WHERE workspace_id = workspace AND person_id = person FOR SHARE;
    RETURN app.runs(workspace, person);
END
$$;

-- FOR SHARE also holds a reviewer's role against demotion.
-- Hold a workspace the acting person is in, and their membership, until their
-- write commits, so the workspace's deletion and their removal wait for the
-- write. Taken before their own row: the deletion holds the workspace, then
-- clears each member's home. False when it is gone or they are not in it.
CREATE FUNCTION app.hold_workspace_member(workspace uuid) RETURNS boolean
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
BEGIN
    IF app.role_in(workspace) IS NULL THEN RETURN false; END IF;
    PERFORM 1 FROM workspaces WHERE id = workspace FOR KEY SHARE;
    IF NOT FOUND THEN RETURN false; END IF;
    PERFORM 1 FROM workspace_members
        WHERE workspace_id = workspace AND person_id = app.person_id() FOR SHARE;
    RETURN FOUND;
END
$$;

-- A database whose tables were emptied gets a fresh salt on first use.
CREATE FUNCTION app.sign_in_salt() RETURNS uuid
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE value uuid;
BEGIN
    IF app.person_id() IS NOT NULL THEN RETURN NULL; END IF;
    SELECT salt INTO value FROM sign_in_salt;
    IF NOT FOUND THEN
        INSERT INTO sign_in_salt DEFAULT VALUES ON CONFLICT DO NOTHING;
        SELECT salt INTO STRICT value FROM sign_in_salt;
    END IF;
    RETURN value;
END
$$;

-- Lock one window before reading the clock. Refusals never extend the wait.
CREATE FUNCTION app.sign_in_retry_after(lane text, slot integer) RETURNS integer
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE
    recent timestamptz[];
    sampled timestamptz;
    span CONSTANT interval := interval '1 minute';
    allowance CONSTANT integer := CASE lane WHEN 'callback' THEN 30 ELSE 60 END;
BEGIN
    IF app.person_id() IS NOT NULL THEN RAISE insufficient_privilege; END IF;
    INSERT INTO sign_in_windows (step, bucket) VALUES (lane, slot) ON CONFLICT DO NOTHING;
    SELECT attempts INTO STRICT recent FROM sign_in_windows
        WHERE step = lane AND bucket = slot FOR UPDATE;
    sampled := clock_timestamp();
    recent := ARRAY(SELECT t FROM unnest(recent) t WHERE t > sampled - span ORDER BY t);
    IF cardinality(recent) >= allowance THEN
        RETURN greatest(1, least(60, ceil(extract(epoch FROM recent[1] + span - sampled))::integer));
    END IF;
    UPDATE sign_in_windows SET attempts = array_append(recent, sampled)
        WHERE step = lane AND bucket = slot;
    RETURN NULL;
END
$$;

-- Only the callback holding the state can consume its verifier.
CREATE FUNCTION app.save_login_attempt(started text, challenge text, verifier text)
RETURNS void LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
BEGIN
    IF app.person_id() IS NOT NULL THEN RETURN; END IF;
    DELETE FROM login_attempts WHERE expires_at < now();
    INSERT INTO login_attempts (state, nonce, pkce_verifier, expires_at)
        VALUES (started, challenge, verifier, now() + interval '10 minutes');
END
$$;

CREATE FUNCTION app.take_login_attempt(started text)
RETURNS TABLE(nonce text, pkce_verifier text)
LANGUAGE sql SECURITY DEFINER SET search_path = public, pg_temp AS $$
    DELETE FROM login_attempts WHERE app.person_id() IS NULL AND expires_at < now();
    DELETE FROM login_attempts a WHERE app.person_id() IS NULL AND a.state = started AND a.expires_at > now()
        RETURNING a.nonce, a.pkce_verifier
$$;

-- Sign-in, before anybody is acting: whether an account holds the identity
-- the provider vouched for, whether another holds its address (sign-in never
-- links by address), and recording who signed in. Their id.
CREATE FUNCTION app.identity_known(iss text, sub text) RETURNS boolean
    LANGUAGE sql STABLE SECURITY DEFINER SET search_path = public, pg_temp
    AS $$ SELECT app.person_id() IS NULL AND EXISTS (SELECT 1 FROM persons WHERE issuer = iss AND subject = sub) $$;
CREATE FUNCTION app.address_taken(address text, iss text, sub text) RETURNS boolean
    LANGUAGE sql STABLE SECURITY DEFINER SET search_path = public, pg_temp
    AS $$
        SELECT app.person_id() IS NULL AND EXISTS (SELECT 1 FROM persons
                       WHERE lower(email) = lower(address) AND (issuer, subject) <> (iss, sub))
    $$;
CREATE FUNCTION app.sign_in(new_id uuid, iss text, sub text, address text, verified boolean, provider_name text)
    RETURNS uuid
    LANGUAGE sql SECURITY DEFINER SET search_path = public, pg_temp AS $$
    INSERT INTO persons (id, issuer, subject, email, email_verified, name)
    SELECT new_id, iss, sub, address, verified, provider_name WHERE app.person_id() IS NULL
    ON CONFLICT (issuer, subject)
    DO UPDATE SET email = EXCLUDED.email, email_verified = EXCLUDED.email_verified,
                  name = EXCLUDED.name, last_sign_in_at = now()
    RETURNING id
$$;

-- The live session of the `wanted` kind a token's hash names, and its person,
-- while nobody is acting: the check each kind's own makes, marking it active,
-- when `mark`, at most once a minute. Not the app's to call.
CREATE FUNCTION app.live_session(token bytea, wanted text, mark boolean)
    RETURNS TABLE (id uuid, email text, name text, display_name text, seconds_left bigint)
    LANGUAGE sql SET search_path = public, pg_temp AS $$
    WITH live AS MATERIALIZED (
        SELECT s.token_hash, p.id, p.email, p.name, p.display_name,
               floor(extract(epoch FROM s.expires_at - now()))::bigint AS seconds_left
        FROM sessions s JOIN persons p ON p.id = s.person_id
        WHERE app.person_id() IS NULL AND s.token_hash = token AND s.kind = wanted
          AND s.expires_at > now()
    ),
    touched AS (
        UPDATE sessions SET last_active_at = statement_timestamp()
        WHERE mark AND sessions.token_hash = (SELECT live.token_hash FROM live)
          AND sessions.last_active_at < statement_timestamp() - interval '1 minute'
    )
    SELECT live.id, live.email, live.name, live.display_name, live.seconds_left FROM live
$$;

-- How a request learns who is acting: a browser by its cookie's session, the
-- CLI by its bearer token's, and neither by the other's. Signing out ends
-- each by the same hash: a browser's, with the provider's session it stood
-- on, if any; the CLI's, with whose it was. Sign-in also clears expired
-- sessions. A page's background loop rechecks a browser's with
-- `app.session_held`, which is no sign of a person there.
CREATE FUNCTION app.session(token bytea)
    RETURNS TABLE (id uuid, email text, name text, display_name text, seconds_left bigint)
    LANGUAGE sql SECURITY DEFINER SET search_path = public, pg_temp
    AS $$ SELECT * FROM app.live_session(token, 'browser', true) $$;
CREATE FUNCTION app.session_held(token bytea)
    RETURNS TABLE (id uuid, email text, name text, display_name text, seconds_left bigint)
    LANGUAGE sql SECURITY DEFINER SET search_path = public, pg_temp
    AS $$ SELECT * FROM app.live_session(token, 'browser', false) $$;
CREATE FUNCTION app.cli_session(token bytea)
    RETURNS TABLE (id uuid, email text, name text, display_name text, seconds_left bigint)
    LANGUAGE sql SECURITY DEFINER SET search_path = public, pg_temp
    AS $$ SELECT * FROM app.live_session(token, 'cli', true) $$;
-- A sync holds its own live sign-in through commit. Taking a row lock
-- directly would require granting the app UPDATE on sessions.
CREATE FUNCTION app.hold_machine(token bytea) RETURNS uuid
    LANGUAGE sql SECURITY DEFINER SET search_path = public, pg_temp AS $$
    SELECT machine_id FROM sessions
    WHERE person_id = app.person_id() AND token_hash = token AND kind = 'cli'
      AND expires_at > clock_timestamp()
    FOR KEY SHARE
$$;
CREATE FUNCTION app.end_session(token bytea) RETURNS text
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE whose uuid; ended text;
BEGIN
    IF app.person_id() IS NOT NULL THEN RETURN NULL; END IF;
    SELECT s.person_id INTO whose FROM sessions s WHERE s.token_hash = token AND s.kind = 'browser';
    IF NOT FOUND THEN RETURN NULL; END IF;
    PERFORM app.deny_device_approvals(whose);
    DELETE FROM sessions s WHERE s.token_hash = token AND s.kind = 'browser'
        RETURNING s.provider_session INTO ended;
    RETURN ended;
END
$$;
CREATE FUNCTION app.end_cli_session(token bytea) RETURNS uuid
    LANGUAGE sql SECURITY DEFINER SET search_path = public, pg_temp AS $$
    DELETE FROM sessions WHERE app.person_id() IS NULL AND token_hash = token AND kind = 'cli'
    RETURNING person_id
$$;
CREATE FUNCTION app.forget_expired_sessions() RETURNS void
    LANGUAGE sql SECURITY DEFINER SET search_path = public, pg_temp
    AS $$ DELETE FROM sessions WHERE app.person_id() IS NULL AND expires_at < now() $$;

-- A CLI's sign-in begun, while nobody is acting: its device code's hash, the
-- user code to answer it by, and the client. Those expired go first, so a
-- user code is free again once its sign-in has lapsed. How long it lasts and
-- how long to wait between polls, in seconds; no row when the user code is
-- another's.
CREATE FUNCTION app.start_device_sign_in(code_hash bytea, code text, agent text)
    RETURNS TABLE (expires_in integer, poll_interval integer)
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
BEGIN
    IF app.person_id() IS NOT NULL THEN RETURN; END IF;
    DELETE FROM device_authorizations d WHERE d.expires_at < now();
    RETURN QUERY
        INSERT INTO device_authorizations AS d (device_code_hash, user_code, user_agent, expires_at)
        VALUES (code_hash, code, left(agent, 400), now() + interval '10 minutes')
        ON CONFLICT (user_code) DO NOTHING
        RETURNING extract(epoch FROM d.expires_at - d.created_at)::integer, d.poll_interval;
END
$$;

-- A CLI's poll, while nobody is acting, by its device code's hash: what RFC
-- 8628 §3.5 answers it. A poll sooner than the interval since the last adds
-- five seconds to it. Answered, the poll that finds it deletes it, and an
-- approved one becomes its approver's CLI session for 90 days, under
-- `token`'s hash and at the redeeming request's `place`: whose, and its
-- seconds left.
CREATE FUNCTION app.poll_device_sign_in(code_hash bytea, token bytea, place text)
    RETURNS TABLE (outcome text, person uuid, seconds_left bigint)
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE asked device_authorizations%ROWTYPE; lasts bigint;
BEGIN
    IF app.person_id() IS NOT NULL THEN RETURN; END IF;
    SELECT * INTO asked FROM device_authorizations d WHERE d.device_code_hash = code_hash FOR UPDATE;
    IF NOT FOUND THEN
        RETURN QUERY SELECT 'invalid_grant', NULL::uuid, NULL::bigint;
        RETURN;
    END IF;
    IF asked.expires_at <= now() THEN
        RETURN QUERY SELECT 'expired_token', NULL::uuid, NULL::bigint;
        RETURN;
    END IF;
    IF asked.polled_at > now() - make_interval(secs => asked.poll_interval) THEN
        UPDATE device_authorizations d SET polled_at = now(), poll_interval = least(d.poll_interval + 5, 60)
            WHERE d.device_code_hash = code_hash;
        RETURN QUERY SELECT 'slow_down', NULL::uuid, NULL::bigint;
        RETURN;
    END IF;
    IF asked.state = 'pending' THEN
        UPDATE device_authorizations d SET polled_at = now() WHERE d.device_code_hash = code_hash;
        RETURN QUERY SELECT 'authorization_pending', NULL::uuid, NULL::bigint;
        RETURN;
    END IF;
    DELETE FROM device_authorizations d WHERE d.device_code_hash = code_hash;
    IF asked.state = 'denied' THEN
        RETURN QUERY SELECT 'access_denied', NULL::uuid, NULL::bigint;
        RETURN;
    END IF;
    INSERT INTO sessions (token_hash, person_id, expires_at, user_agent, kind, location, machine_id, machine_name)
        VALUES (token, asked.approved_by, now() + interval '90 days', asked.user_agent, 'cli', place,
                gen_random_uuid(), asked.machine_name)
        RETURNING floor(extract(epoch FROM sessions.expires_at - now()))::bigint INTO lasts;
    RETURN QUERY SELECT 'signed_in', asked.approved_by, lasts;
END
$$;

-- Hold the acting person's misses on the device page, and refuse them past
-- ten in ten minutes: what every code they type passes first, so none is
-- guessed. Not the app's to call.
CREATE FUNCTION app.hold_device_misses(me uuid) RETURNS void
    LANGUAGE plpgsql SET search_path = public, pg_temp AS $$
BEGIN
    PERFORM pg_advisory_xact_lock(app.person_lock(me));
    DELETE FROM device_code_misses WHERE missed_at < clock_timestamp() - interval '10 minutes';
    IF (SELECT count(*) FROM device_code_misses WHERE person_id = me) >= 10 THEN
        RAISE EXCEPTION 'Too many wrong codes. Try again within ten minutes.' USING ERRCODE = '54000';
    END IF;
END
$$;

-- The CLI sign-in waiting on a user code, for the acting person to answer:
-- the client that asked, and the seconds since. A code that names none is a
-- miss.
CREATE FUNCTION app.device_request(code text)
    RETURNS TABLE (user_agent text, seconds_ago bigint)
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE me uuid := app.person_id();
BEGIN
    IF me IS NULL THEN RETURN; END IF;
    PERFORM app.hold_device_misses(me);
    RETURN QUERY SELECT d.user_agent, floor(extract(epoch FROM now() - d.created_at))::bigint
        FROM device_authorizations d
        WHERE d.user_code = code AND d.state = 'pending' AND d.expires_at > now();
    IF NOT FOUND THEN
        INSERT INTO device_code_misses (person_id) VALUES (me);
    END IF;
END
$$;

-- The acting person answers, from the live browser session `browser`, the
-- CLI sign-in waiting on a user code: approves it, binding it to themselves,
-- or denies it. Whether one was waiting; a code that names none is a miss.
-- The session is checked under the person's lock, which signing out of the
-- others takes too. An approval lapses two minutes on: the CLI is polling, at
-- most a minute apart.
CREATE FUNCTION app.answer_device_request(browser bytea, code text, approve boolean, machine text) RETURNS boolean
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE me uuid := app.person_id();
BEGIN
    IF me IS NULL THEN RETURN false; END IF;
    PERFORM app.hold_device_misses(me);
    PERFORM 1 FROM sessions s WHERE s.token_hash = browser AND s.person_id = me
        AND s.kind = 'browser' AND s.expires_at > now();
    IF NOT FOUND THEN
        RAISE EXCEPTION 'This browser is signed out. Sign in again to answer a code.'
            USING ERRCODE = '42501';
    END IF;
    UPDATE device_authorizations
        SET state = CASE WHEN approve THEN 'approved' ELSE 'denied' END,
            approved_by = CASE WHEN approve THEN me END,
            machine_name = CASE WHEN approve THEN machine END,
            expires_at = CASE WHEN approve THEN least(expires_at, now() + interval '2 minutes')
                              ELSE expires_at END
        WHERE user_code = code AND state = 'pending' AND expires_at > now();
    IF FOUND THEN RETURN true; END IF;
    INSERT INTO device_code_misses (person_id) VALUES (me);
    RETURN false;
END
$$;

-- Deny `whose` approved codes no CLI has redeemed yet, as ending a browser
-- session of theirs does: how many. An approval in flight holds the person's
-- lock, so it is waited for, and seen under READ COMMITTED. Not the app's to
-- call.
CREATE FUNCTION app.deny_device_approvals(whose uuid) RETURNS bigint
    LANGUAGE plpgsql SET search_path = public, pg_temp AS $$
DECLARE denied bigint;
BEGIN
    PERFORM pg_advisory_xact_lock(app.person_lock(whose));
    UPDATE device_authorizations SET state = 'denied', approved_by = NULL, machine_name = NULL
        WHERE approved_by = whose AND state = 'approved';
    GET DIAGNOSTICS denied = ROW_COUNT;
    RETURN denied;
END
$$;

-- The same, for the acting person ending sessions of their own.
CREATE FUNCTION app.void_device_approvals() RETURNS bigint
    LANGUAGE sql SECURITY DEFINER SET search_path = public, pg_temp AS $$
    SELECT CASE WHEN app.person_id() IS NULL THEN 0 ELSE app.deny_device_approvals(app.person_id()) END
$$;

-- Assistant history remains private to its author, in the workspace it was
-- asked in while they belong to it.
CREATE TABLE agent_conversations (
    id uuid PRIMARY KEY,
    person_id uuid NOT NULL REFERENCES persons(id) ON DELETE CASCADE,
    workspace_id uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    title text NOT NULL CHECK (length(title) BETWEEN 1 AND 80),
    updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (id, person_id)
);
CREATE INDEX agent_conversations_person ON agent_conversations(person_id, workspace_id, updated_at DESC);
-- Prune finds expired history without reading the rest.
CREATE INDEX agent_conversations_updated ON agent_conversations(updated_at);
ALTER TABLE agent_conversations ENABLE ROW LEVEL SECURITY;
GRANT SELECT, DELETE, INSERT (id, person_id, workspace_id, title),
    UPDATE (updated_at) ON agent_conversations TO telmoni_app;
CREATE POLICY agent_conversations_author ON agent_conversations TO telmoni_app
    USING (person_id = app.person_id() AND app.role_in(workspace_id) IS NOT NULL);

-- How long a conversation lasts without a new question, for reads and prune
-- alike (`telmoni_agent::HISTORY_DAYS`, which a test holds to it).
CREATE FUNCTION app.agent_history_window() RETURNS interval
    LANGUAGE sql IMMUTABLE AS $$ SELECT interval '30 days' $$;

CREATE TABLE agent_turns (
    id uuid PRIMARY KEY,
    request_id uuid NOT NULL,
    conversation_id uuid NOT NULL,
    person_id uuid NOT NULL,
    -- Whether its form named no conversation: the same form sent again must
    -- say the same.
    opening boolean NOT NULL,
    question text NOT NULL CHECK (length(question) BETWEEN 1 AND 4000),
    answer text NOT NULL DEFAULT '' CHECK (octet_length(answer) <= 32768),
    state text NOT NULL CHECK (state IN ('searching', 'answering', 'complete', 'limited', 'stopped', 'failed')),
    -- Whether a worker still answers it, defined once for every query.
    running boolean GENERATED ALWAYS AS (state IN ('searching', 'answering')) STORED,
    sources jsonb NOT NULL DEFAULT '[]' CHECK (jsonb_typeof(sources) = 'array'),
    created_at timestamptz NOT NULL DEFAULT now(),
    -- Bound at admission past the worker's own timeout, so only a worker that
    -- died leaves a turn to this.
    deadline timestamptz NOT NULL,
    FOREIGN KEY (conversation_id, person_id) REFERENCES agent_conversations(id, person_id) ON DELETE CASCADE,
    UNIQUE (person_id, request_id)
);
CREATE INDEX agent_turns_conversation ON agent_turns(conversation_id, created_at, id);
-- A second tab or replica cannot start another simultaneous paid request.
CREATE UNIQUE INDEX agent_turns_one_active ON agent_turns(person_id) WHERE running;
ALTER TABLE agent_turns ENABLE ROW LEVEL SECURITY;
GRANT SELECT, INSERT (id, conversation_id, person_id, opening, question, request_id, state, deadline),
    UPDATE (state, answer, sources) ON agent_turns TO telmoni_app;
CREATE POLICY agent_turns_author ON agent_turns TO telmoni_app
    USING (person_id = app.person_id() AND EXISTS (SELECT 1 FROM agent_conversations c WHERE c.id = conversation_id));

-- A worker may still be using its provider when a stop or deletion commits.
-- Its reservation outlives the conversation and expires if the worker dies.
CREATE TABLE agent_slots (
    turn_id uuid PRIMARY KEY,
    person_id uuid REFERENCES persons(id) ON DELETE SET NULL,
    deadline timestamptz NOT NULL
);
ALTER TABLE agent_slots ENABLE ROW LEVEL SECURITY;
GRANT SELECT, INSERT, DELETE ON agent_slots TO telmoni_app;
CREATE POLICY agent_slots_author ON agent_slots TO telmoni_app
    USING (person_id = app.person_id())
    WITH CHECK (person_id = app.person_id() AND EXISTS (
        SELECT 1 FROM agent_turns t WHERE t.id = turn_id AND t.running AND t.deadline = agent_slots.deadline
    ));

-- Usage survives conversation deletion so history controls cannot reset a cap.
CREATE TABLE agent_usage (
    id uuid PRIMARY KEY,
    request_id uuid NOT NULL,
    person_id uuid NOT NULL REFERENCES persons(id) ON DELETE CASCADE,
    -- When it is charged, after any wait on a lock: the transaction's own
    -- start would age it early.
    asked_at timestamptz NOT NULL DEFAULT statement_timestamp(),
    UNIQUE (person_id, request_id)
);
CREATE INDEX agent_usage_person ON agent_usage(person_id, asked_at);
-- The daily cap counts, and prune deletes, by time alone.
CREATE INDEX agent_usage_asked ON agent_usage(asked_at);
ALTER TABLE agent_usage ENABLE ROW LEVEL SECURITY;
GRANT SELECT, INSERT (id, person_id, request_id) ON agent_usage TO telmoni_app;
CREATE POLICY agent_usage_author ON agent_usage TO telmoni_app USING (person_id = app.person_id());

-- Installation limits include other authors, whose rows the policies hide.
CREATE FUNCTION app.agent_slots_in_use() RETURNS bigint
    LANGUAGE sql STABLE SECURITY DEFINER SET search_path = public, pg_temp
    AS $$ SELECT count(*) FROM agent_slots WHERE deadline > statement_timestamp() $$;

CREATE FUNCTION app.agent_questions_in_last_day() RETURNS bigint
    LANGUAGE sql STABLE SECURITY DEFINER SET search_path = public, pg_temp
    AS $$ SELECT count(*) FROM agent_usage WHERE asked_at > statement_timestamp() - interval '1 day' $$;

-- How long a form the assistant holds no record of may still be sent
-- (`telmoni_agent::FORM_DAYS`, which a test holds to it), and how far ahead
-- of this clock the server that rendered it may have dated it.
CREATE FUNCTION app.agent_form_lifetime() RETURNS interval
    LANGUAGE sql IMMUTABLE AS $$ SELECT interval '30 days' $$;
CREATE FUNCTION app.agent_form_skew() RETURNS interval
    LANGUAGE sql IMMUTABLE AS $$ SELECT interval '5 minutes' $$;

-- Whether `request` is a form id the app minted (UUID version 7, whose first
-- 48 bits are its time in milliseconds) inside that lifetime. A usage receipt
-- is kept for the lifetime and the allowance together (`app.prune_agent`),
-- so a form whose receipt is gone is refused, never charged again.
CREATE FUNCTION app.agent_form_fresh(request uuid) RETURNS boolean
    LANGUAGE sql STABLE AS $$
    SELECT COALESCE(uuid_extract_version(request) = 7
        AND minted > statement_timestamp() - app.agent_form_lifetime()
        AND minted <= statement_timestamp() + app.agent_form_skew(), false)
    FROM (SELECT to_timestamp(('x' || substr(replace(request::text, '-', ''), 1, 12))::bit(48)::bigint / 1000.0) AS minted) form
    $$;

-- These are public documentation passages, never tenant data, searched by
-- meaning as well as by words.
CREATE EXTENSION IF NOT EXISTS vector;
CREATE TABLE agent_passages (
    key bytea PRIMARY KEY CHECK (octet_length(key) = 32),
    title text NOT NULL,
    -- A path on this site; which pages are cited is the caller's to pass.
    url text NOT NULL CHECK (url ~ '^/([^/\\]|$)'),
    body text NOT NULL,
    embedding vector(768) NOT NULL,
    tsv tsvector GENERATED ALWAYS AS (to_tsvector('simple', title || ' ' || body)) STORED,
    used_at timestamptz NOT NULL DEFAULT now()
);
ALTER TABLE agent_passages ENABLE ROW LEVEL SECURITY;
GRANT SELECT, INSERT (key, title, url, body, embedding), UPDATE (used_at) ON agent_passages TO telmoni_app;
CREATE POLICY passages_index ON agent_passages TO telmoni_app USING (app.person_id() IS NULL);
CREATE INDEX agent_passages_words ON agent_passages USING gin(tsv);

-- Fixed bounds prevent a request from using maintenance to erase live data.
CREATE FUNCTION app.prune_agent() RETURNS void
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp
    AS $$
    BEGIN
        IF app.person_id() IS NOT NULL THEN RETURN; END IF;
        UPDATE agent_turns SET state = 'failed'
          WHERE running AND deadline < now();
        DELETE FROM agent_slots WHERE deadline <= now();
        DELETE FROM agent_conversations WHERE updated_at < now() - app.agent_history_window()
          AND NOT EXISTS (SELECT 1 FROM agent_turns t WHERE t.conversation_id = agent_conversations.id AND t.running);
        DELETE FROM agent_usage WHERE asked_at < now() - (app.agent_form_lifetime() + app.agent_form_skew());
        DELETE FROM agent_passages WHERE used_at < now() - interval '30 days';
    END
    $$;

-- An interrupted worker fails an active run; an explicit Stop already changed its state.
CREATE FUNCTION app.fail_agent_turn(turn uuid) RETURNS void
    LANGUAGE sql SECURITY DEFINER SET search_path = public, pg_temp
    AS $$ UPDATE agent_turns SET state = 'failed' WHERE id = turn AND person_id = app.person_id() AND running $$;

-- ── what machines share: memories and evaluations ───────────────────────────
-- Each record's place in its workspace's feed, so a machine asks for what
-- came after the last place it read. Taken under `app.sync_lock`.
CREATE SEQUENCE sync_feed;
GRANT USAGE ON SEQUENCE sync_feed TO telmoni_app;

-- A memory is its author's, shared between their machines while they belong
-- to the workspace, by the id its first machine gave it. Every version is
-- kept: an edit made from an older version stands beside the newer ones
-- until a change from the newest settles them, and a retirement is a version
-- too, so a machine that last read before it learns of it. `seq` moves with
-- each version and each review, for its author's machines.
--
-- A private head can advance while the last approval stays in team_memories.
CREATE TABLE memories (
    workspace_id uuid NOT NULL,
    id uuid NOT NULL,
    author_id uuid NOT NULL,
    audience text NOT NULL CHECK (audience IN ('personal', 'team')),
    version bigint NOT NULL CHECK (version >= 1),
    seq bigint NOT NULL,
    PRIMARY KEY (workspace_id, id),
    FOREIGN KEY (workspace_id, author_id)
        REFERENCES workspace_members (workspace_id, person_id) ON DELETE CASCADE
);
CREATE INDEX memories_feed ON memories (workspace_id, author_id, seq);
ALTER TABLE memories ENABLE ROW LEVEL SECURITY;
GRANT SELECT, INSERT (workspace_id, id, author_id, audience, version, seq),
    UPDATE (version, seq) ON memories TO telmoni_app;
CREATE POLICY memories_read ON memories FOR SELECT TO telmoni_app
    USING (app.role_in(workspace_id) IS NOT NULL
        AND (author_id = app.person_id()
             OR (audience = 'team' AND app.manages(workspace_id))));
CREATE POLICY memories_write ON memories FOR INSERT TO telmoni_app
    WITH CHECK (author_id = app.person_id() AND app.role_in(workspace_id) IS NOT NULL);
CREATE POLICY memories_author ON memories FOR UPDATE TO telmoni_app
    USING (author_id = app.person_id() AND app.role_in(workspace_id) IS NOT NULL);
-- A review moves a team memory on: to the version it accepted, or its place in
-- its author's feed for a decline.
CREATE POLICY memories_review ON memories FOR UPDATE TO telmoni_app
    USING (audience = 'team' AND app.manages(workspace_id));

-- `telmoni_types::memory`, field for field.
CREATE TABLE memory_versions (
    workspace_id uuid NOT NULL,
    memory_id uuid NOT NULL,
    version bigint NOT NULL,
    base bigint NOT NULL CHECK (base >= 0 AND base < version),
    -- The change that made it: sent again, it makes nothing more.
    request_id uuid NOT NULL,
    fact text NOT NULL CHECK (length(fact) BETWEEN 1 AND 500),
    reason text CHECK (length(reason) BETWEEN 1 AND 500),
    kind text NOT NULL CHECK (kind IN ('preference', 'correction', 'decision', 'pointer')),
    scope text NOT NULL CHECK (scope IN ('everywhere', 'project', 'paths')),
    repository text CHECK (length(repository) BETWEEN 1 AND 200),
    paths text[] NOT NULL CHECK (cardinality(paths) <= 20),
    clients text[] NOT NULL CHECK (cardinality(clients) <= 20),
    models text[] NOT NULL CHECK (cardinality(models) <= 20),
    state text NOT NULL CHECK (state IN ('proposed', 'active', 'stale', 'retired')),
    source text NOT NULL CHECK (source IN ('developer', 'agent')),
    source_client text CHECK (length(source_client) BETWEEN 1 AND 200),
    source_model text CHECK (length(source_model) BETWEEN 1 AND 200),
    written_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (workspace_id, memory_id, version),
    UNIQUE (workspace_id, memory_id, request_id),
    FOREIGN KEY (workspace_id, memory_id) REFERENCES memories (workspace_id, id) ON DELETE CASCADE,
    CHECK ((scope = 'everywhere') = (repository IS NULL)),
    CHECK ((scope = 'paths') = (cardinality(paths) > 0)),
    CHECK ((source = 'agent') = (source_client IS NOT NULL)),
    CHECK (source = 'agent' OR source_model IS NULL)
);
-- The public pointer always names approved text. Withdrawal has its own
-- number and time so the private retirement payload stays with the author.
CREATE TABLE team_memories (
    workspace_id uuid NOT NULL,
    memory_id uuid NOT NULL,
    author_id uuid NOT NULL,
    proposer text NOT NULL,
    accepted bigint NOT NULL,
    seq bigint NOT NULL,
    retired bigint CHECK (retired > accepted),
    retired_at timestamptz,
    CHECK ((retired IS NULL) = (retired_at IS NULL)),
    PRIMARY KEY (workspace_id, memory_id),
    FOREIGN KEY (workspace_id, memory_id, accepted)
        REFERENCES memory_versions (workspace_id, memory_id, version) ON DELETE CASCADE
);
CREATE INDEX team_memories_feed ON team_memories (workspace_id, seq);
ALTER TABLE team_memories ENABLE ROW LEVEL SECURITY;
GRANT SELECT ON team_memories TO telmoni_app;
CREATE POLICY team_memories_read ON team_memories FOR SELECT TO telmoni_app
    USING (app.role_in(workspace_id) IS NOT NULL);

-- A membership cascade leaves no version to pull. Invalidate even an empty feed.
CREATE FUNCTION app.invalidate_memory_feed() RETURNS trigger
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
BEGIN
    UPDATE workspaces SET memory_generation = gen_random_uuid() WHERE id = OLD.workspace_id;
    RETURN OLD;
END
$$;
CREATE TRIGGER invalidate_memory_feed AFTER DELETE ON team_memories
    FOR EACH ROW EXECUTE FUNCTION app.invalidate_memory_feed();

-- Kept as written: a version is never changed or removed but with its memory.
-- Its author reads every version, a reviewer every version of a team memory,
-- and any other member only the one accepted.
ALTER TABLE memory_versions ENABLE ROW LEVEL SECURITY;
GRANT SELECT, INSERT (workspace_id, memory_id, version, base, request_id, fact, reason, kind,
    scope, repository, paths, clients, models, state, source, source_client, source_model)
    ON memory_versions TO telmoni_app;
CREATE POLICY memory_versions_read ON memory_versions FOR SELECT TO telmoni_app
    USING (EXISTS (SELECT 1 FROM memories m
                   WHERE m.workspace_id = memory_versions.workspace_id AND m.id = memory_id)
        OR EXISTS (SELECT 1 FROM team_memories t
                   WHERE (t.workspace_id, t.memory_id, t.accepted) =
                         (memory_versions.workspace_id, memory_versions.memory_id, memory_versions.version)));
CREATE POLICY memory_versions_write ON memory_versions FOR INSERT TO telmoni_app
    WITH CHECK (EXISTS (SELECT 1 FROM memories m
                        WHERE m.workspace_id = memory_versions.workspace_id AND m.id = memory_id
                          AND (m.author_id = app.person_id()
                               OR (m.audience = 'team' AND app.manages(m.workspace_id)))));

-- What a review of a proposal for the team came to, once for each version
-- proposed: accepted, with the version made in the words accepted (the
-- proposal's, or its reviewer's edit of them), or declined. The reviewer's
-- name is kept as it was, as the audit log keeps its actor's.
CREATE TABLE memory_reviews (
    workspace_id uuid NOT NULL,
    memory_id uuid NOT NULL,
    version bigint NOT NULL,
    -- The review's own id: sent again, it makes nothing more.
    request_id uuid NOT NULL,
    outcome text NOT NULL CHECK (outcome IN ('accepted', 'declined')),
    accepted bigint CHECK (accepted = version + 1),
    edited boolean NOT NULL DEFAULT false CHECK (NOT edited OR outcome = 'accepted'),
    FOREIGN KEY (workspace_id, memory_id, accepted)
        REFERENCES memory_versions (workspace_id, memory_id, version) ON DELETE CASCADE,
    reviewer_id uuid REFERENCES persons (id) ON DELETE SET NULL,
    reviewer_label text NOT NULL,
    reviewed_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (workspace_id, memory_id, version),
    UNIQUE (workspace_id, memory_id, request_id),
    FOREIGN KEY (workspace_id, memory_id, version)
        REFERENCES memory_versions (workspace_id, memory_id, version) ON DELETE CASCADE,
    CHECK ((outcome = 'accepted') = (accepted IS NOT NULL))
);
CREATE INDEX memory_reviews_reviewer ON memory_reviews (reviewer_id) WHERE reviewer_id IS NOT NULL;
ALTER TABLE memory_reviews ENABLE ROW LEVEL SECURITY;
GRANT SELECT, INSERT (workspace_id, memory_id, version, request_id, outcome, accepted,
    reviewer_id, reviewer_label, edited) ON memory_reviews TO telmoni_app;
CREATE POLICY memory_reviews_read ON memory_reviews FOR SELECT TO telmoni_app
    USING (EXISTS (SELECT 1 FROM memories m
                   WHERE m.workspace_id = memory_reviews.workspace_id AND m.id = memory_id)
        OR EXISTS (SELECT 1 FROM team_memories t
                   WHERE (t.workspace_id, t.memory_id, t.accepted) =
                         (memory_reviews.workspace_id, memory_reviews.memory_id, memory_reviews.accepted)
                     AND t.retired IS NULL));
CREATE POLICY memory_reviews_write ON memory_reviews FOR INSERT TO telmoni_app
    WITH CHECK (reviewer_id = app.person_id() AND app.manages(workspace_id)
        AND EXISTS (SELECT 1 FROM memories m
                    WHERE m.workspace_id = memory_reviews.workspace_id AND m.id = memory_id
                      AND m.audience = 'team'
                      AND m.version = coalesce(memory_reviews.accepted, memory_reviews.version))
        AND EXISTS (SELECT 1 FROM memory_versions p
                    WHERE (p.workspace_id, p.memory_id, p.version) =
                          (memory_reviews.workspace_id, memory_reviews.memory_id, memory_reviews.version)
                      AND p.state = 'proposed')
        AND (accepted IS NULL OR EXISTS (
            SELECT 1 FROM memory_versions a
            WHERE (a.workspace_id, a.memory_id, a.version) =
                  (memory_reviews.workspace_id, memory_reviews.memory_id, memory_reviews.accepted)
              AND a.state = 'active' AND a.base = memory_reviews.version
              AND a.request_id = memory_reviews.request_id)));

-- Serialize direct publication with the feed. Only a review can replace the
-- approved payload, even when its author withdraws it.
CREATE FUNCTION app.publish_memory(workspace uuid, memory uuid, version bigint) RETURNS boolean
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE
    author uuid;
    current_state text;
    written timestamptz;
BEGIN
    IF app.role_in($1) IS NULL THEN RETURN false; END IF;
    PERFORM pg_advisory_xact_lock(app.sync_lock($1));
    SELECT m.author_id, v.state, v.written_at INTO author, current_state, written
    FROM memories m JOIN memory_versions v
      ON (v.workspace_id, v.memory_id, v.version) = (m.workspace_id, m.id, m.version)
    WHERE m.workspace_id = $1 AND m.id = $2 AND m.audience = 'team' AND m.version = $3
    FOR UPDATE OF m;
    IF NOT FOUND THEN RETURN false; END IF;

    IF current_state = 'retired' AND author = app.person_id() THEN
        UPDATE team_memories SET retired = $3, retired_at = written, seq = nextval('sync_feed')
        WHERE workspace_id = $1 AND memory_id = $2 AND retired IS NULL AND accepted < $3;
        RETURN FOUND;
    END IF;
    IF current_state <> 'active' OR NOT app.manages($1) THEN RETURN false; END IF;
    INSERT INTO team_memories AS t (workspace_id, memory_id, author_id, proposer, accepted, seq)
    SELECT $1, $2, author, app.person_label(p.display_name, p.name, p.email), $3, nextval('sync_feed')
    FROM persons p JOIN memory_reviews r ON r.workspace_id = $1 AND r.memory_id = $2
    WHERE p.id = author AND r.accepted = $3 AND r.reviewer_id = app.person_id()
    ON CONFLICT (workspace_id, memory_id) DO UPDATE
        SET accepted = EXCLUDED.accepted, proposer = EXCLUDED.proposer, seq = EXCLUDED.seq,
            retired = NULL, retired_at = NULL
        WHERE coalesce(t.retired, t.accepted) < EXCLUDED.accepted;
    RETURN FOUND;
END
$$;

-- An evaluation's record, as one member shared it with the workspace: every
-- member reads it, and nobody changes it once sent. Records outlive their
-- sender's membership; their account's deletion leaves them unsigned.
CREATE TABLE evaluations (
    workspace_id uuid NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    id uuid NOT NULL,
    sent_by uuid REFERENCES persons (id) ON DELETE SET NULL,
    label text NOT NULL CHECK (length(label) BETWEEN 1 AND 200),
    kind text NOT NULL CHECK (length(kind) BETWEEN 1 AND 200),
    repository text NOT NULL CHECK (length(repository) BETWEEN 1 AND 200),
    baseline text CHECK (baseline IN ('passed', 'failed')),
    set_name text CHECK (length(set_name) BETWEEN 1 AND 200),
    new_release boolean NOT NULL,
    blind boolean NOT NULL,
    judge text CHECK (length(judge) BETWEEN 1 AND 200),
    seq bigint NOT NULL,
    recorded_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (workspace_id, id)
);
CREATE INDEX evaluations_feed ON evaluations (workspace_id, seq);
CREATE INDEX evaluations_sender ON evaluations (sent_by) WHERE sent_by IS NOT NULL;
ALTER TABLE evaluations ENABLE ROW LEVEL SECURITY;
GRANT SELECT, INSERT (workspace_id, id, sent_by, label, kind, repository, baseline, set_name,
    new_release, blind, judge, seq) ON evaluations TO telmoni_app;
CREATE POLICY evaluations_read ON evaluations FOR SELECT TO telmoni_app
    USING (app.role_in(workspace_id) IS NOT NULL);
CREATE POLICY evaluations_send ON evaluations FOR INSERT TO telmoni_app
    WITH CHECK (sent_by = app.person_id() AND app.role_in(workspace_id) IS NOT NULL);

-- One run of a record, in the order it was sent; a measure not taken is NULL.
CREATE TABLE evaluation_runs (
    workspace_id uuid NOT NULL,
    evaluation_id uuid NOT NULL,
    position smallint NOT NULL CHECK (position BETWEEN 0 AND 19),
    client text NOT NULL CHECK (length(client) BETWEEN 1 AND 200),
    client_version text CHECK (length(client_version) BETWEEN 1 AND 200),
    model text CHECK (length(model) BETWEEN 1 AND 200),
    mode text CHECK (length(mode) BETWEEN 1 AND 200),
    effort text CHECK (length(effort) BETWEEN 1 AND 200),
    ended text NOT NULL CHECK (ended IN ('finished', 'failed', 'stopped')),
    tests text CHECK (tests IN ('passed', 'failed')),
    files bigint CHECK (files >= 0),
    added bigint CHECK (added >= 0),
    removed bigint CHECK (removed >= 0),
    seconds bigint CHECK (seconds >= 0),
    tokens bigint CHECK (tokens >= 0),
    requests bigint CHECK (requests >= 0),
    score double precision CHECK (score BETWEEN 0 AND 100),
    kept boolean NOT NULL,
    PRIMARY KEY (workspace_id, evaluation_id, position),
    FOREIGN KEY (workspace_id, evaluation_id)
        REFERENCES evaluations (workspace_id, id) ON DELETE CASCADE
);
CREATE UNIQUE INDEX evaluation_runs_one_kept ON evaluation_runs (workspace_id, evaluation_id) WHERE kept;
ALTER TABLE evaluation_runs ENABLE ROW LEVEL SECURITY;
GRANT SELECT, INSERT (workspace_id, evaluation_id, position, client, client_version, model, mode,
    effort, ended, tests, files, added, removed, seconds, tokens, requests, score, kept)
    ON evaluation_runs TO telmoni_app;
CREATE POLICY evaluation_runs_read ON evaluation_runs FOR SELECT TO telmoni_app
    USING (EXISTS (SELECT 1 FROM evaluations e
                   WHERE e.workspace_id = evaluation_runs.workspace_id AND e.id = evaluation_id));
-- A record's runs go in with it, in the transaction that sent it: once sent,
-- nobody adds to it.
CREATE POLICY evaluation_runs_send ON evaluation_runs FOR INSERT TO telmoni_app
    WITH CHECK (EXISTS (SELECT 1 FROM evaluations e
                        WHERE e.workspace_id = evaluation_runs.workspace_id AND e.id = evaluation_id
                          AND e.sent_by = app.person_id()
                          AND e.xmin = pg_current_xact_id()::xid));

-- ── MCP clients ─────────────────────────────────────────────────────────────

-- Clients registered by RFC 7591, all public: no secret, PKCE instead. A
-- client sends people back only to an address it registered. Registration is
-- open, so a client nobody connected within a day is forgotten.
CREATE TABLE mcp_clients (
    id            uuid        PRIMARY KEY DEFAULT gen_random_uuid(),
    name          text        NOT NULL CHECK (length(name) BETWEEN 1 AND 80),
    redirect_uris text[]      NOT NULL CHECK (cardinality(redirect_uris) BETWEEN 1 AND 5),
    created_at    timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX mcp_clients_created_idx ON mcp_clients (created_at);

-- A member's consent, waiting for its client to redeem it: once, within five
-- minutes, from the address it was issued for, with the verifier whose S256
-- is `challenge`. It ends with the membership it was given in.
CREATE TABLE mcp_codes (
    code_hash    bytea       PRIMARY KEY CHECK (octet_length(code_hash) = 32),
    client_id    uuid        NOT NULL REFERENCES mcp_clients (id) ON DELETE CASCADE,
    workspace_id uuid        NOT NULL,
    person_id    uuid        NOT NULL,
    redirect_uri text        NOT NULL,
    challenge    text        NOT NULL CHECK (challenge ~ '^[A-Za-z0-9_-]{43}$'),
    expires_at   timestamptz NOT NULL,
    FOREIGN KEY (workspace_id, person_id)
        REFERENCES workspace_members (workspace_id, person_id) ON DELETE CASCADE
);
CREATE INDEX mcp_codes_expires_idx ON mcp_codes (expires_at);
CREATE INDEX mcp_codes_member_idx ON mcp_codes (workspace_id, person_id);
CREATE INDEX mcp_codes_client_idx ON mcp_codes (client_id);

-- A client a member let into one workspace: an access token good for an hour
-- and a refresh token replaced each time it is used, both kept as hashes, for
-- 90 days. Leaving the workspace, or its going, ends it.
CREATE TABLE mcp_grants (
    id                uuid        PRIMARY KEY DEFAULT gen_random_uuid(),
    client_id         uuid        NOT NULL REFERENCES mcp_clients (id) ON DELETE CASCADE,
    workspace_id      uuid        NOT NULL,
    person_id         uuid        NOT NULL,
    access_hash       bytea       NOT NULL UNIQUE CHECK (octet_length(access_hash) = 32),
    access_expires_at timestamptz NOT NULL,
    refresh_hash      bytea       NOT NULL UNIQUE CHECK (octet_length(refresh_hash) = 32),
    created_at        timestamptz NOT NULL DEFAULT now(),
    expires_at        timestamptz NOT NULL,
    -- Touched at most once a minute as it is used (`app.mcp_grant`).
    last_active_at    timestamptz NOT NULL DEFAULT now(),
    FOREIGN KEY (workspace_id, person_id)
        REFERENCES workspace_members (workspace_id, person_id) ON DELETE CASCADE
);
CREATE INDEX mcp_grants_person_idx ON mcp_grants (person_id);
CREATE INDEX mcp_grants_member_idx ON mcp_grants (workspace_id, person_id);
CREATE INDEX mcp_grants_client_idx ON mcp_grants (client_id);
CREATE INDEX mcp_grants_expires_idx ON mcp_grants (expires_at);

-- Registrations take turns, so the count of unconnected clients holds.
CREATE FUNCTION app.mcp_register_lock() RETURNS bigint
    LANGUAGE sql IMMUTABLE AS $$ SELECT hashtextextended('mcp.register', 11) $$;

-- Registering a client, while nobody is acting: clients never connected
-- within a day and lapsed grants go first, and past 1,000 clients never
-- connected it is refused. The new client's id.
CREATE FUNCTION app.register_mcp_client(client_name text, uris text[]) RETURNS uuid
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE made uuid;
BEGIN
    IF app.person_id() IS NOT NULL THEN RETURN NULL; END IF;
    PERFORM pg_advisory_xact_lock(app.mcp_register_lock());
    DELETE FROM mcp_grants g WHERE g.expires_at < now();
    DELETE FROM mcp_codes k WHERE k.expires_at < now();
    DELETE FROM mcp_clients c WHERE c.created_at < now() - interval '1 day'
        AND NOT EXISTS (SELECT 1 FROM mcp_grants g WHERE g.client_id = c.id)
        AND NOT EXISTS (SELECT 1 FROM mcp_codes k WHERE k.client_id = c.id);
    IF (SELECT count(*) FROM mcp_clients c
        WHERE NOT EXISTS (SELECT 1 FROM mcp_grants g WHERE g.client_id = c.id)) >= 1000 THEN
        RAISE EXCEPTION 'Too many clients are registering. Try again tomorrow.' USING ERRCODE = '54000';
    END IF;
    INSERT INTO mcp_clients (name, redirect_uris) VALUES (client_name, uris) RETURNING id INTO made;
    RETURN made;
END
$$;

-- The client a consent page names: what it is called and where it may send
-- people back to.
CREATE FUNCTION app.mcp_client(client uuid) RETURNS TABLE (name text, redirect_uris text[])
    LANGUAGE sql STABLE SECURITY DEFINER SET search_path = public, pg_temp
    AS $$ SELECT c.name, c.redirect_uris FROM mcp_clients c WHERE c.id = client $$;

-- The acting person, from the live browser session `browser`, lets a client
-- into a workspace of theirs: the code, by its hash, that the client redeems
-- from `uri`, one of its own, with the verifier of `pkce`. Whether it was
-- made: not for a stranger to the workspace, or an address the client never
-- registered.
CREATE FUNCTION app.issue_mcp_code(browser bytea, code bytea, client uuid, workspace uuid, uri text, pkce text)
    RETURNS boolean
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE me uuid := app.person_id();
BEGIN
    IF me IS NULL THEN RETURN false; END IF;
    PERFORM 1 FROM sessions s WHERE s.token_hash = browser AND s.person_id = me
        AND s.kind = 'browser' AND s.expires_at > now();
    IF NOT FOUND THEN
        RAISE EXCEPTION 'This browser is signed out. Sign in again to connect a client.'
            USING ERRCODE = '42501';
    END IF;
    IF NOT app.is_member(workspace, me)
       OR NOT EXISTS (SELECT 1 FROM mcp_clients c WHERE c.id = client AND uri = ANY (c.redirect_uris)) THEN
        RETURN false;
    END IF;
    INSERT INTO mcp_codes (code_hash, client_id, workspace_id, person_id, redirect_uri, challenge, expires_at)
        VALUES (code, client, workspace, me, uri, pkce, now() + interval '5 minutes');
    RETURN true;
END
$$;

-- A client redeems a code, while nobody is acting: the code goes whatever the
-- outcome, and becomes a grant only for the client and address it was issued
-- to, before it lapsed, with the verifier's S256 (`proof`) and for `target`'s
-- workspace when the client names one (RFC 8707), under the two hashes given.
-- The grant, whose it is, its workspace and the access token's seconds;
-- nothing otherwise.
CREATE FUNCTION app.redeem_mcp_code(code bytea, client uuid, uri text, proof text, target uuid,
                                    access bytea, refresh bytea)
    RETURNS TABLE (grant_id uuid, person uuid, workspace uuid, seconds_left bigint)
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE asked mcp_codes%ROWTYPE;
BEGIN
    IF app.person_id() IS NOT NULL THEN RETURN; END IF;
    DELETE FROM mcp_codes k WHERE k.code_hash = code RETURNING * INTO asked;
    IF NOT FOUND OR asked.expires_at <= now() OR asked.client_id <> client
       OR asked.redirect_uri <> uri OR asked.challenge <> proof
       OR asked.workspace_id <> coalesce(target, asked.workspace_id) THEN
        RETURN;
    END IF;
    RETURN QUERY
        INSERT INTO mcp_grants AS g (client_id, workspace_id, person_id, access_hash, access_expires_at,
                                     refresh_hash, expires_at)
        VALUES (client, asked.workspace_id, asked.person_id, access, now() + interval '1 hour',
                refresh, now() + interval '90 days')
        RETURNING g.id, g.person_id, g.workspace_id,
                  floor(extract(epoch FROM g.access_expires_at - now()))::bigint;
END
$$;

-- A client trades its refresh token for a new pair, while nobody is acting:
-- the old pair stops working, and the new access token lasts no longer than
-- the grant. As a redeemed code's answer, `target` too; nothing once the grant
-- lapsed, was revoked, or is another client's or another workspace's.
CREATE FUNCTION app.refresh_mcp_grant(refresh bytea, client uuid, target uuid, access_new bytea,
                                      refresh_new bytea)
    RETURNS TABLE (grant_id uuid, person uuid, workspace uuid, seconds_left bigint)
    LANGUAGE sql SECURITY DEFINER SET search_path = public, pg_temp AS $$
    UPDATE mcp_grants g
        SET access_hash = access_new, refresh_hash = refresh_new,
            access_expires_at = least(now() + interval '1 hour', g.expires_at)
        WHERE app.person_id() IS NULL AND g.refresh_hash = refresh AND g.client_id = client
          AND g.workspace_id = coalesce(target, g.workspace_id) AND g.expires_at > now()
        RETURNING g.id, g.person_id, g.workspace_id,
                  floor(extract(epoch FROM g.access_expires_at - now()))::bigint
$$;

-- Whom an MCP call acts for, and in which workspace, by its access token,
-- while nobody is acting: touched at most once a minute.
CREATE FUNCTION app.mcp_grant(access bytea)
    RETURNS TABLE (grant_id uuid, person uuid, workspace uuid)
    LANGUAGE sql SECURITY DEFINER SET search_path = public, pg_temp AS $$
    WITH live AS MATERIALIZED (
        SELECT g.id, g.person_id, g.workspace_id FROM mcp_grants g
        WHERE app.person_id() IS NULL AND g.access_hash = access
          AND g.access_expires_at > now() AND g.expires_at > now()
    ),
    touched AS (
        UPDATE mcp_grants SET last_active_at = statement_timestamp()
        WHERE mcp_grants.id = (SELECT live.id FROM live)
          AND mcp_grants.last_active_at < statement_timestamp() - interval '1 minute'
    )
    SELECT live.id, live.person_id, live.workspace_id FROM live
$$;

-- Held until commit, so creation and redemption cannot race a creator's demotion.
CREATE FUNCTION app.hold_inviter(workspace uuid, creator uuid) RETURNS void
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
BEGIN
    IF NOT app.hold_manager(workspace, creator) THEN
        RAISE EXCEPTION 'That invitation is no longer available.' USING ERRCODE = '22023';
    END IF;
END
$$;

CREATE FUNCTION app.admit_invitation(workspace uuid, request uuid, invited_as text, address text, token bytea)
    RETURNS boolean LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
-- The per-address allowance counts the inbox: a `+tag` after the local part
-- reaches the same one, and so does a Gmail address however it is dotted,
-- under either of Gmail's domains; what is counted leaves both out.
DECLARE me uuid := app.person_id(); previous invitation_usage%ROWTYPE;
        mailbox text := lower(btrim(address));
        inbox text := regexp_replace(mailbox, '\+[^@]*@', '@');
        recipient bytea := sha256(convert_to(CASE
            WHEN split_part(inbox, '@', 2) IN ('gmail.com', 'googlemail.com')
            THEN replace(split_part(inbox, '@', 1), '.', '') || '@gmail.com'
            ELSE inbox END, 'UTF8'));
BEGIN
    IF NOT app.manages(workspace) THEN
        RAISE EXCEPTION 'Only an owner or admin can invite people.' USING ERRCODE = '42501';
    END IF;
    -- Account deletion takes the same lock before touching memberships; the
    -- caller may hold it already.
    PERFORM pg_advisory_xact_lock(app.person_lock(me));
    PERFORM app.hold_inviter(workspace, me);
    IF recipient IS NOT NULL THEN
        PERFORM pg_advisory_xact_lock(app.recipient_lock(recipient));
    END IF;
    DELETE FROM invitation_usage WHERE created_at < clock_timestamp() - interval '1 day';
    -- Any invitation a week past its acceptance or its expiry goes, with the
    -- address it was sent to.
    DELETE FROM invites WHERE coalesce(accepted_at, expires_at) < clock_timestamp() - interval '7 days';
    SELECT * INTO previous FROM invitation_usage WHERE sender = me AND request_id = request;
    IF FOUND THEN
        IF previous.workspace_id <> workspace OR previous.role <> invited_as
           OR previous.recipient_hash IS DISTINCT FROM recipient THEN
            RAISE EXCEPTION 'That invitation request has already been used.' USING ERRCODE = '22023';
        END IF;
        RETURN false;
    END IF;
    IF (SELECT count(*) FROM invitation_usage WHERE sender = me AND created_at > clock_timestamp() - interval '1 hour') >= 20 THEN
        RAISE EXCEPTION 'You can create 20 invitations an hour. Try again later.' USING ERRCODE = '22023';
    END IF;
    IF recipient IS NOT NULL AND (SELECT count(*) FROM invitation_usage WHERE recipient_hash = recipient) >= 3 THEN
        RAISE EXCEPTION 'An invitation cannot be sent to that address right now. Try again tomorrow.' USING ERRCODE = '22023';
    END IF;
    INSERT INTO invitation_usage(request_id, sender, workspace_id, role, recipient_hash)
    VALUES(request, me, workspace, invited_as, recipient);
    INSERT INTO invites (id, workspace_id, token_hash, role, created_by, expires_at, email)
        VALUES (gen_random_uuid(), workspace, token, invited_as, me, now() + interval '168 hours', mailbox);
    RETURN true;
END
$$;

CREATE FUNCTION app.guard_invitation() RETURNS trigger
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
BEGIN
    PERFORM app.hold_inviter(NEW.workspace_id, NEW.created_by);
    RETURN NEW;
END
$$;
CREATE TRIGGER invites_guard AFTER INSERT ON invites FOR EACH ROW EXECUTE FUNCTION app.guard_invitation();

-- Whether the caller sees this membership.
CREATE FUNCTION app.is_member(workspace uuid, person uuid) RETURNS boolean
    LANGUAGE sql STABLE SET search_path = public, pg_temp
    AS $$ SELECT EXISTS (SELECT 1 FROM workspace_members WHERE workspace_id = workspace AND person_id = person) $$;

-- Write an event as the acting person did it, for `app.audit` and the
-- functions here that record for someone who cannot (a joining, a lost
-- grant). Nobody else's name goes in as actor. Not the app's to call.
CREATE FUNCTION app.write_audit(workspace uuid, action text, detail text)
    RETURNS void
    LANGUAGE sql SET search_path = public, pg_temp AS $$
    INSERT INTO audit_events (workspace_id, actor_id, actor_label, action, detail)
    SELECT workspace, p.id, app.person_label(p.display_name, p.name, p.email),
           action, coalesce(detail, '')
    FROM persons p WHERE p.id = app.person_id();
$$;

-- Record an event as the acting person, the app's one way in. A member may
-- record their own leaving and what they share, so membership, not a role,
-- is what it asks first; the rest is the owner's, or whoever runs the
-- workspace.
CREATE FUNCTION app.audit(workspace uuid, action text, detail text)
    RETURNS void
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp
    AS $$
    BEGIN
        IF app.role_in(workspace) IS NULL THEN
            RAISE EXCEPTION 'Only a member records what happens in a workspace.' USING ERRCODE = '42501';
        END IF;
        IF NOT coalesce(CASE
            WHEN action IN ('member.left','member.account_deleted','memory.created','memory.changed',
                            'memory.retired','evaluation.recorded') THEN true
            WHEN action IN ('member.created','workspace.created')
                THEN app.role_in(workspace) = 'owner'
            WHEN action IN ('workspace.renamed','member.invited','member.role_changed','member.removed','invite.revoked',
                            'memory.accepted','memory.declined')
                THEN app.manages(workspace)
            ELSE false END, false) THEN
            RAISE EXCEPTION 'You cannot record that action.' USING ERRCODE = '42501';
        END IF;
        PERFORM app.write_audit(workspace, action, detail);
    END
    $$;

-- What an invitation offers, for whoever holds its token: they are not a
-- member yet, so they cannot read the tables. Holding the token is the right.
CREATE FUNCTION app.invited_email(address text) RETURNS boolean
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = public, pg_temp AS $$
    SELECT app.person_id() IS NULL AND EXISTS(SELECT 1 FROM invites
                  WHERE lower(email) = lower(address)
                    AND accepted_at IS NULL AND expires_at > now())
$$;

CREATE FUNCTION app.invite_preview(token bytea)
    RETURNS TABLE (workspace_name text, workspace_id uuid, role text,
                   expired boolean, used boolean, already_member boolean)
    LANGUAGE sql STABLE SECURITY DEFINER SET search_path = public, pg_temp
    AS $$
        SELECT w.name, w.id, i.role, i.expires_at <= now(), i.accepted_at IS NOT NULL,
               app.role_in(w.id) IS NOT NULL
        FROM invites i JOIN workspaces w ON w.id = i.workspace_id
        WHERE i.token_hash = token
    $$;

-- Join through an invitation row: as its role, spending it, recorded in the
-- workspace's audit log. Shared by the link and the account's list.
-- Somebody already a member just gets the workspace's id back and leaves the
-- invitation for whoever it was meant for.
CREATE FUNCTION app.join_by(invite invites) RETURNS uuid
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp
    AS $$
    DECLARE
        me uuid := app.person_id();
    BEGIN
        IF EXISTS (SELECT 1 FROM workspace_members WHERE workspace_id = invite.workspace_id AND person_id = me) THEN
            RETURN invite.workspace_id;
        END IF;
        IF invite.accepted_at IS NOT NULL THEN
            RAISE EXCEPTION 'That invitation has already been used.' USING ERRCODE = '22023';
        END IF;
        IF invite.expires_at <= now() THEN
            RAISE EXCEPTION 'That invitation has expired. Ask for a new one.' USING ERRCODE = '22023';
        END IF;
        INSERT INTO workspace_members (workspace_id, person_id, role) VALUES (invite.workspace_id, me, invite.role);
        UPDATE invites SET accepted_by = me, accepted_at = now() WHERE id = invite.id;
        PERFORM app.write_audit(invite.workspace_id, 'member.joined', 'as ' || invite.role);
        RETURN invite.workspace_id;
    END
    $$;

-- Accept an invitation by its link's token. Returns the workspace's id.
CREATE FUNCTION app.accept_invite(token bytea) RETURNS uuid
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp
    AS $$
    DECLARE
        invite invites%ROWTYPE;
    BEGIN
        IF app.person_id() IS NULL THEN
            RAISE EXCEPTION 'Sign in to accept an invitation.' USING ERRCODE = '42501';
        END IF;
        SELECT * INTO invite FROM invites WHERE token_hash = token;
        IF NOT FOUND THEN
            RAISE EXCEPTION 'That invitation is not there.' USING ERRCODE = 'P0002';
        END IF;
        PERFORM app.hold_inviter(invite.workspace_id, invite.created_by);
        -- Their row after the workspace, as `accept_my_invite` takes it: an
        -- account deletion holding it is waited for, and then nobody joins.
        PERFORM 1 FROM persons WHERE id = app.person_id() FOR SHARE;
        IF NOT FOUND THEN
            RAISE EXCEPTION 'That invitation is not there.' USING ERRCODE = 'P0002';
        END IF;
        SELECT * INTO invite FROM invites WHERE token_hash = token FOR UPDATE;
        IF NOT FOUND THEN
            RAISE EXCEPTION 'That invitation is no longer available.' USING ERRCODE = '22023';
        END IF;
        RETURN app.join_by(invite);
    END
    $$;

-- The open invitations addressed to the acting person's verified email.
CREATE FUNCTION app.my_invites()
    RETURNS TABLE (id uuid, workspace_name text, role text, invited_by text, expires_at timestamptz)
    LANGUAGE sql STABLE SECURITY DEFINER SET search_path = public, pg_temp
    AS $$
        SELECT i.id, w.name, i.role, app.person_label(b.display_name, b.name, b.email), i.expires_at
        FROM persons me
        JOIN invites i ON lower(i.email) = lower(me.email)
        JOIN workspaces w ON w.id = i.workspace_id
        LEFT JOIN persons b ON b.id = i.created_by
        WHERE me.id = app.person_id() AND me.email_verified
          AND i.accepted_at IS NULL AND i.expires_at > now()
          AND NOT EXISTS (SELECT 1 FROM workspace_members m
                          WHERE m.workspace_id = i.workspace_id AND m.person_id = me.id)
        ORDER BY i.created_at
    $$;

-- Accept one of `my_invites` without its link.
CREATE FUNCTION app.accept_my_invite(invite_id uuid) RETURNS uuid
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp
    AS $$
    DECLARE
        invite invites%ROWTYPE;
    BEGIN
        SELECT i.* INTO invite FROM invites i JOIN persons me ON lower(i.email) = lower(me.email)
        WHERE i.id = invite_id AND me.id = app.person_id() AND me.email_verified;
        IF NOT FOUND THEN
            RAISE EXCEPTION 'That invitation is not there.' USING ERRCODE = 'P0002';
        END IF;
        PERFORM app.hold_inviter(invite.workspace_id, invite.created_by);
        -- Their row after the workspace, the order the workspace's deletion
        -- takes them in; the address is checked again under it.
        PERFORM 1 FROM persons me WHERE me.id = app.person_id() AND me.email_verified
            AND lower(me.email) = lower(invite.email) FOR SHARE;
        IF NOT FOUND THEN
            RAISE EXCEPTION 'That invitation is not there.' USING ERRCODE = 'P0002';
        END IF;
        SELECT * INTO invite FROM invites WHERE id = invite_id FOR UPDATE;
        IF NOT FOUND THEN
            RAISE EXCEPTION 'That invitation is no longer available.' USING ERRCODE = '22023';
        END IF;
        RETURN app.join_by(invite);
    END
    $$;

-- Declining one: the invitation is for this person alone, so they may end it.
-- The workspace's log records it here, under the address it was sent to:
-- they never joined, so their names are not the workspace's to read. False
-- when there was nothing to decline.
CREATE FUNCTION app.decline_my_invite(invite_id uuid) RETURNS boolean
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp
    AS $$
    DECLARE
        workspace  uuid;
        invited_as text;
        address    text;
    BEGIN
        -- The workspace is held before the invitation, as its deletion takes them.
        SELECT i.workspace_id INTO workspace FROM invites i JOIN persons me ON me.id = app.person_id()
        WHERE i.id = invite_id AND me.email_verified
          AND lower(i.email) = lower(me.email) AND i.accepted_at IS NULL;
        PERFORM 1 FROM workspaces w WHERE w.id = workspace FOR KEY SHARE;
        IF NOT FOUND THEN
            RETURN false;
        END IF;
        DELETE FROM invites i USING persons me
        WHERE i.id = invite_id AND me.id = app.person_id() AND me.email_verified
          AND lower(i.email) = lower(me.email) AND i.accepted_at IS NULL
        RETURNING i.role, i.email INTO invited_as, address;
        IF NOT FOUND THEN
            RETURN false;
        END IF;
        INSERT INTO audit_events (workspace_id, actor_label, action, detail)
        VALUES (workspace, address, 'invite.declined', 'as ' || invited_as);
        RETURN true;
    END
    $$;

-- Invitations cannot restore authority after a departure or demotion, and a
-- home chosen in the workspace ends with the membership. The person's row is
-- not waited for: one another transaction holds for more than a key check
-- keeps its home until their next change, which drops a home they no longer
-- belong to (`store::set_display_name`).
CREATE FUNCTION app.revoke_member_grants() RETURNS trigger
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE removed bigint;
BEGIN
    IF TG_OP = 'DELETE' THEN
        UPDATE persons p SET home_workspace_id = NULL
        FROM (SELECT id FROM persons WHERE id = OLD.person_id
                AND home_workspace_id = OLD.workspace_id FOR NO KEY UPDATE SKIP LOCKED) chosen
        WHERE p.id = chosen.id;
    END IF;
    IF TG_OP = 'DELETE' OR (OLD.role <> NEW.role AND NEW.role = 'member') THEN
        DELETE FROM invites WHERE workspace_id = OLD.workspace_id
          AND created_by = OLD.person_id AND accepted_at IS NULL;
        GET DIAGNOSTICS removed = ROW_COUNT;
        -- Not while the workspace itself goes.
        IF removed > 0 AND EXISTS (SELECT 1 FROM workspaces WHERE id = OLD.workspace_id) THEN
            PERFORM app.write_audit(OLD.workspace_id, 'invite.revoked',
                                    'creator no longer manages members');
        END IF;
    END IF;
    RETURN NULL;
END
$$;
CREATE TRIGGER workspace_members_revoke_grants AFTER DELETE OR UPDATE OF role ON workspace_members
    FOR EACH ROW EXECUTE FUNCTION app.revoke_member_grants();

-- The update lock serializes changes; a rollback or unchanged role sends nothing.
CREATE FUNCTION app.notify_role_change() RETURNS trigger
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
BEGIN
    INSERT INTO role_changes (workspace_id, person_id, old_role, new_role)
    VALUES (NEW.workspace_id, NEW.person_id, OLD.role, NEW.role);
    RETURN NULL;
END
$$;
CREATE TRIGGER workspace_members_notify_role_change AFTER UPDATE OF role ON workspace_members
    FOR EACH ROW WHEN (OLD.role IS DISTINCT FROM NEW.role)
    EXECUTE FUNCTION app.notify_role_change();

-- The app calls only what is listed here; the rest (`join_by`, `write_audit`,
-- the holds and the triggers) runs inside these. A function added above is
-- the owner's alone until it is listed, and a test holds the list.
REVOKE ALL ON ALL FUNCTIONS IN SCHEMA app FROM PUBLIC;
GRANT EXECUTE ON FUNCTION
    -- What the policies and the app's own queries ask.
    app.utc(timestamptz), app.person_id(), app.role_in(uuid), app.runs(uuid, uuid), app.manages(uuid),
    app.managed_workspaces(), app.shares_workspace(uuid), app.is_founding(uuid),
    app.has_members(uuid), app.person_label(text, text, text),
    app.hours_left(timestamptz), app.agent_history_window(),
    app.agent_form_lifetime(), app.agent_form_skew(), app.agent_form_fresh(uuid),
    -- Advisory-lock keys.
    app.person_lock(uuid), app.identity_lock(text, text),
    app.address_lock(text), app.billing_lock(uuid),
    app.members_lock(uuid), app.agent_questions_lock(), app.sync_lock(uuid),
    -- What machines share.
    app.publish_memory(uuid, uuid, bigint),
    -- Sign-in and sessions.
    app.sign_in_salt(), app.sign_in_retry_after(text, integer),
    app.save_login_attempt(text, text, text), app.take_login_attempt(text),
    app.identity_known(text, text), app.address_taken(text, text, text),
    app.sign_in(uuid, text, text, text, boolean, text), app.session(bytea), app.session_held(bytea),
    app.end_session(bytea), app.forget_expired_sessions(),
    -- The CLI's sign-in and sessions.
    app.start_device_sign_in(bytea, text, text), app.poll_device_sign_in(bytea, bytea, text),
    app.device_request(text), app.answer_device_request(bytea, text, boolean, text), app.void_device_approvals(),
    app.cli_session(bytea), app.hold_machine(bytea), app.end_cli_session(bytea),
    -- MCP clients, the codes members give them and their grants.
    app.register_mcp_client(text, text[]), app.mcp_client(uuid),
    app.issue_mcp_code(bytea, bytea, uuid, uuid, text, text),
    app.redeem_mcp_code(bytea, uuid, text, text, uuid, bytea, bytea),
    app.refresh_mcp_grant(bytea, uuid, uuid, bytea, bytea), app.mcp_grant(bytea),
    -- Workspaces, invitations and the log.
    app.audit(uuid, text, text), app.invited_email(text),
    app.admit_invitation(uuid, uuid, text, text, bytea), app.invite_preview(bytea), app.accept_invite(bytea),
    app.my_invites(), app.accept_my_invite(uuid), app.decline_my_invite(uuid),
    app.hold_workspace_member(uuid),
    -- The assistant.
    app.agent_slots_in_use(), app.agent_questions_in_last_day(), app.prune_agent(), app.fail_agent_turn(uuid)
TO telmoni_app;

-- ── grants and policies ─────────────────────────────────────────────────────

-- People: each sees themselves and whoever they share a workspace with,
-- and changes only their own choices here; a home workspace must be one
-- of theirs. Sign-in writes everything else, through `app.sign_in`. Deleting
-- an account deletes what hangs off the person.
ALTER TABLE persons ENABLE ROW LEVEL SECURITY;
GRANT SELECT, DELETE ON persons TO telmoni_app;
GRANT UPDATE (display_name, home_workspace_id) ON persons TO telmoni_app;
CREATE POLICY persons_read ON persons FOR SELECT TO telmoni_app
    USING (id = app.person_id() OR app.shares_workspace(id));
CREATE POLICY persons_own ON persons FOR UPDATE TO telmoni_app
    USING (id = app.person_id())
    WITH CHECK (id = app.person_id()
        AND (home_workspace_id IS NULL OR app.role_in(home_workspace_id) IS NOT NULL));
CREATE POLICY persons_delete ON persons FOR DELETE TO telmoni_app
    USING (id = app.person_id());

-- Sessions: each person's own. Who a token belongs to is asked before anybody
-- is acting, through `app.session` and `app.cli_session`. The app starts a
-- browser's alone: a CLI's comes only from a code approved on the device
-- page (`app.poll_device_sign_in`).
ALTER TABLE sessions ENABLE ROW LEVEL SECURITY;
GRANT SELECT, DELETE ON sessions TO telmoni_app;
GRANT INSERT (token_hash, person_id, expires_at, provider_session, user_agent, location) ON sessions TO telmoni_app;
CREATE POLICY sessions_own ON sessions TO telmoni_app
    USING (person_id = app.person_id())
    WITH CHECK (person_id = app.person_id());

-- MCP grants: each person's own, to read and end; the clients they connected,
-- by name. The tokens' hashes stay with the functions that issue and check
-- them, and codes with theirs.
ALTER TABLE mcp_clients ENABLE ROW LEVEL SECURITY;
ALTER TABLE mcp_codes ENABLE ROW LEVEL SECURITY;
ALTER TABLE mcp_grants ENABLE ROW LEVEL SECURITY;
GRANT SELECT (id, name) ON mcp_clients TO telmoni_app;
CREATE POLICY mcp_clients_connected ON mcp_clients FOR SELECT TO telmoni_app
    USING (EXISTS (SELECT 1 FROM mcp_grants g
                   WHERE g.client_id = mcp_clients.id AND g.person_id = app.person_id()));
GRANT SELECT (id, client_id, workspace_id, person_id, created_at, expires_at, last_active_at), DELETE
    ON mcp_grants TO telmoni_app;
CREATE POLICY mcp_grants_own ON mcp_grants TO telmoni_app
    USING (person_id = app.person_id());

-- Deletion codes: each person's own.
ALTER TABLE deletion_codes ENABLE ROW LEVEL SECURITY;
GRANT SELECT, INSERT, DELETE ON deletion_codes TO telmoni_app;
GRANT UPDATE (code_hash, sent_at, expires_at, misses, counting_at) ON deletion_codes TO telmoni_app;
CREATE POLICY deletion_codes_own ON deletion_codes TO telmoni_app
    USING (person_id = app.person_id())
    WITH CHECK (person_id = app.person_id());

ALTER TABLE login_attempts ENABLE ROW LEVEL SECURITY;
ALTER TABLE device_authorizations ENABLE ROW LEVEL SECURITY;
ALTER TABLE device_code_misses ENABLE ROW LEVEL SECURITY;

-- Columns the app may change are granted by name, here and below: which
-- tenancy or membership a row belongs to is never the app's to rewrite.
ALTER TABLE workspaces ENABLE ROW LEVEL SECURITY;
GRANT SELECT, INSERT, DELETE ON workspaces TO telmoni_app;
GRANT UPDATE (name) ON workspaces TO telmoni_app;
-- A member reads it; so does its founder in the moment before they join it.
-- `created_by` is read off the row itself, not through `is_founding()`: an
-- INSERT ... RETURNING checks this policy against the row being inserted,
-- which a function cannot see yet.
CREATE POLICY workspaces_read ON workspaces FOR SELECT TO telmoni_app
    USING (app.role_in(id) IS NOT NULL OR (created_by = app.person_id() AND NOT app.has_members(id)));
CREATE POLICY workspaces_found ON workspaces FOR INSERT TO telmoni_app
    WITH CHECK (created_by = app.person_id());
CREATE POLICY workspaces_update ON workspaces FOR UPDATE TO telmoni_app
    USING (app.manages(id))
    WITH CHECK (app.manages(id));
-- Its owner's alone, and never the one made with their account, which goes
-- with it.
CREATE POLICY workspaces_delete ON workspaces FOR DELETE TO telmoni_app
    USING (NOT is_default AND app.role_in(id) = 'owner');

ALTER TABLE workspace_members ENABLE ROW LEVEL SECURITY;
GRANT SELECT, INSERT, DELETE ON workspace_members TO telmoni_app;
GRANT UPDATE (role) ON workspace_members TO telmoni_app;
CREATE POLICY members_read ON workspace_members FOR SELECT TO telmoni_app
    USING (app.role_in(workspace_id) IS NOT NULL);
-- Joining directly: only the founder making themselves owner. Invitations
-- come in through `app.join_by`.
CREATE POLICY members_join ON workspace_members FOR INSERT TO telmoni_app
    WITH CHECK (role = 'owner' AND person_id = app.person_id() AND app.is_founding(workspace_id));
-- Roles: the owner changes anyone's but makes nobody owner; an admin changes
-- anyone's but the owner's.
CREATE POLICY members_change_role ON workspace_members FOR UPDATE TO telmoni_app
    USING (role <> 'owner' AND app.manages(workspace_id))
    WITH CHECK (role <> 'owner' AND app.manages(workspace_id));
-- Leaving or removing: never the owner, whose workspace ends by its deletion or
-- with their account.
CREATE POLICY members_remove ON workspace_members FOR DELETE TO telmoni_app
    USING (role <> 'owner' AND (person_id = app.person_id() OR app.manages(workspace_id)));

ALTER TABLE role_changes ENABLE ROW LEVEL SECURITY;
GRANT SELECT, DELETE ON role_changes TO telmoni_app;
CREATE POLICY role_changes_read ON role_changes FOR SELECT TO telmoni_app
    USING (person_id = app.person_id());
CREATE POLICY role_changes_dismiss ON role_changes FOR DELETE TO telmoni_app
    USING (person_id = app.person_id());

ALTER TABLE invites ENABLE ROW LEVEL SECURITY;
GRANT SELECT, DELETE ON invites TO telmoni_app;
CREATE POLICY invites_read ON invites FOR SELECT TO telmoni_app
    USING (app.manages(workspace_id));
CREATE POLICY invites_revoke ON invites FOR DELETE TO telmoni_app
    USING (accepted_at IS NULL AND app.manages(workspace_id));

ALTER TABLE audit_events ENABLE ROW LEVEL SECURITY;
GRANT SELECT ON audit_events TO telmoni_app;
-- Whoever runs the workspace reads everything recorded in it. An export
-- reads thousands of rows: which workspaces they run is asked once.
CREATE POLICY audit_read ON audit_events FOR SELECT TO telmoni_app
    USING (workspace_id IN (SELECT app.managed_workspaces()));
