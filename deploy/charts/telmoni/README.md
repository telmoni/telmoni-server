# The telmoni chart

Install this chart to offer the Telmoni workspace console and its APIs. [Server architecture](../../../ARCHITECTURE.md)

The chart runs one server Deployment and a migration Job from the same image. Supply PostgreSQL with pgvector, an image registry and an OpenID Connect provider for sign-in. The workspace assistant, if enabled, uses a model configured by the operator.

## Before you install

1. **Build and push the image.** From the repository root, set the registry path and tag to the build you want to deploy.

   ```sh
   image=registry.example.com/telmoni/telmoni:my-build
   docker build -t "$image" .
   docker push "$image"
   ```

2. **Prepare the database and sign-in provider.** Use PostgreSQL 17 or later with pgvector, a migration owner and a separate `telmoni_app` login. Register the console's HTTPS callback URL with the provider, for example `https://telmoni.example.com/auth/callback`. [Database and OIDC requirements](../../../README.md#self-host)

3. **Create the two Secrets in the release namespace.** For a new namespace, run `kubectl create namespace telmoni` first. Replace the example values with your credentials. Give the owner login only to the migration Job.

   ```sh
   kubectl --namespace telmoni create secret generic migrator-secrets \
     --from-literal=DATABASE_URL='postgresql://owner:…@db/telmoni'

   kubectl --namespace telmoni create secret generic server-secrets \
     --from-literal=APP_DATABASE_URL='postgresql://telmoni_app:…@db/telmoni' \
     --from-literal=OIDC_CLIENT_SECRET='…'
   ```

## Install

Save your deployment settings in `my-values.yaml`. Use the image you pushed and the address of your database.

```yaml
image:
  repository: registry.example.com/telmoni/telmoni
  tag: my-build

config:
  publicUrl: https://telmoni.example.com

server:
  existingSecret: server-secrets
  env:
    OIDC_ISSUER: https://id.example.com
    OIDC_CLIENT_ID: telmoni
    OIDC_REDIRECT_URL: https://telmoni.example.com/auth/callback

migrator:
  existingSecret: migrator-secrets

networkPolicy:
  database:
    cidrs: [10.0.0.5/32]
```

```sh
helm upgrade --install telmoni deploy/charts/telmoni \
  --namespace telmoni \
  --values my-values.yaml --rollback-on-failure --timeout 10m
```

The command is written for Helm 4. On Helm 3 the flag is `--atomic`.

The home page and guides are off, so `/` opens the console. Set `config.disableWebsite: false` to serve them at `/` and `/docs`.

Point your TLS proxy at the server Service, or enable `gateway.enabled` in a cluster with a Gateway controller and Gateway API installed. The chart accepts HTTP traffic to the pods from any source. Leave `config.trustedProxyHops` at zero unless your network restricts access to the trusted proxy chain and the edge replaces client-supplied forwarding headers.

Clients on a computer with a browser start at `POST /v1/auth/browser-sign-ins` and are approved at `https://telmoni.example.com/device/browser`. Other devices request a code at `POST /v1/auth/device-codes`. Approve the code at `https://telmoni.example.com/device`. The session it gets acts as the person who approved it. MCP clients connect separately at `/mcp/{workspace}`. [Request boundaries](../../../ARCHITECTURE.md#request-boundaries)

## What it makes

| Object | When | What it is for |
| --- | --- | --- |
| Deployment, Service, ConfigMap | Always | The server |
| Job | `migrator.enabled` | Applies the schema before each install and upgrade, as the database's owner |
| NetworkPolicies | `networkPolicy.enabled` | Allow DNS and PostgreSQL for both workloads. The server also accepts HTTP and, by default, can reach IPv4 destinations on TCP port 443. |
| HorizontalPodAutoscaler | `autoscaling.enabled` | More servers under load |
| PodDisruptionBudget | `podDisruptionBudget.enabled` | Limits voluntary disruptions according to `minAvailable` |
| Gateway and HTTPRoutes | `gateway.enabled` | Expose the server over HTTPS, with an optional HTTP redirect |

By default the chart creates a ServiceAccount for each workload. Add an egress rule under `networkPolicy.extraServerEgress` if an integration needs another destination port, such as SMTP. The DNS rule reaches pods labelled `k8s-app: kube-dns` or `k8s-app: node-local-dns` on port 53. The migration Job's policy takes no extra rules, so a cluster whose DNS answers from anywhere else needs `networkPolicy.enabled: false` and policies of your own. [Chart values](values.yaml)

## How a pod runs

- Startup and liveness check the TCP listener. Readiness defaults to `/robots.txt` so public pages can still serve during a database outage.
- Set `server.readinessPath: /readyz` only if traffic requires a writable database. Three consecutive failed probes, five seconds apart, take a pod out of service. A shared database failure or pool saturation can take **all** pods out of service, including the public site. Restrict `/readyz` at the ingress to keep database status internal. Kubernetes probes the pod directly.
- As a user without privileges, with a read-only filesystem, no added capabilities and no Kubernetes API token.
- A new pod is ready before an old one is stopped, and a stopping pod serves for a few seconds more while the load balancer lets go of it.
- Helm rolls the server pods when the ConfigMap generated from `config` and `server.env` changes.
- Put secret settings in the existing Kubernetes Secrets. The chart refuses `APP_DATABASE_URL`, `OIDC_CLIENT_SECRET`, `SMTP_URL` and any name ending in `_API_KEY` under `server.env`, whose values anyone who can read the ConfigMap can see. After updating a server Secret, restart the Deployment so the new pods read it.

## Upgrading

Before upgrading a database with data to keep, test the new image against a restored backup. Until 0.1.0 the core schema is edited in place, so an earlier build's migration can have a different checksum. The migration Job then fails, and the upgrade stops before the Deployment changes. Keep the previous image and a restorable database backup together. [Pre-release schema changes and the chassis transfer procedure](../../../dev/chassis-upgrade.md)

Set the new `image.tag` or `image.digest` and run the install command again. Helm runs the migration before updating the Deployment. On a failed upgrade, `--rollback-on-failure` attempts to restore the previous Kubernetes release. Any database changes already committed persist, and the previous image starts only on the schema it was built with. After a committed migration, going back takes the database backup as well.

## Checks

```sh
helm lint deploy/charts/telmoni --values deploy/charts/telmoni/ci/values.yaml
helm template telmoni deploy/charts/telmoni --values deploy/charts/telmoni/ci/values.yaml
```
