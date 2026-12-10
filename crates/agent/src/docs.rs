//! Changed documentation alone is re-embedded; retrieval combines words and meaning.

use std::collections::HashSet;

use sha2::{Digest, Sha256};
use sqlx::Row;
use telmoni_auth::Auth;
use telmoni_types::Error;

use crate::{
    Document, Source,
    model::{EMBED_BATCH, Model, unavailable},
    store::internal,
};

const MAX_CHARS: usize = 3200;
const MAX_CORPUS_BYTES: usize = 16 * 1024 * 1024;
const MAX_PASSAGES: usize = 1000;
/// Why the model's embeddings go unused: each text asks for one vector.
const MISCOUNTED: &str = "the model returned a different number of vectors than texts";

struct Passage<'a> {
    key: [u8; 32],
    title: &'a str,
    url: &'a str,
    text: &'a str,
}

pub(crate) struct Retrieved {
    pub source: Source,
    pub text: String,
}

/// Why the documentation could not be searched, logged where it is known;
/// the person sees [`unavailable`]. `count` is what broke the rule.
pub(crate) fn rejected(reason: &'static str, count: usize) -> Error {
    tracing::warn!(
        event = "assistant.corpus_rejected",
        reason,
        count,
        "the documentation could not be searched"
    );
    unavailable()
}

pub(crate) async fn search(
    auth: &Auth,
    model: &dyn Model,
    documents: &[Document],
    question: &str,
    index: &tokio::sync::Mutex<()>,
) -> Result<Vec<Retrieved>, Error> {
    let passages = passages(documents, &model.embedding_key())?;
    if passages.is_empty() {
        return Err(rejected("the documentation is empty", 0));
    }
    let keys: Vec<&[u8]> = passages.iter().map(|p| p.key.as_slice()).collect();
    // Only cache population is serialized; each question embeds independently.
    let indexing = index.lock().await;
    let mut tx = auth.scoped(None).await?;
    // Keep hits alive before relying on them. Prune may run while the provider is answering.
    sqlx::query(
        "UPDATE agent_passages SET used_at = now()
         WHERE key = ANY($1) AND used_at < now() - interval '1 day'",
    )
    .bind(&keys)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    let mut known: HashSet<[u8; 32]> =
        sqlx::query_scalar("SELECT key FROM agent_passages WHERE key = ANY($1)")
            .bind(&keys)
            .fetch_all(&mut *tx)
            .await
            .map_err(internal)?
            .into_iter()
            .collect();
    tx.commit().await.map_err(internal)?;
    let missing: Vec<_> = passages.iter().filter(|p| known.insert(p.key)).collect();
    for batch in missing.chunks(EMBED_BATCH) {
        let input: Vec<_> = batch
            .iter()
            .map(|p| format!("{}\n{}", p.title, p.text))
            .collect();
        let vectors = model.embed(&input).await?;
        if vectors.len() != batch.len() {
            return Err(rejected(MISCOUNTED, vectors.len()));
        }
        let mut tx = auth.scoped(None).await?;
        for (passage, embedding) in batch.iter().zip(vectors) {
            sqlx::query(
                "INSERT INTO agent_passages (key, title, url, body, embedding)
                 VALUES ($1, $2, $3, $4, $5::vector)
                 ON CONFLICT (key) DO UPDATE SET used_at = now()",
            )
            .bind(passage.key)
            .bind(passage.title)
            .bind(passage.url)
            .bind(passage.text)
            .bind(embedding.literal())
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
        }
        tx.commit().await.map_err(internal)?;
    }
    drop(indexing);
    let embedding = match model.embed(&[question.to_owned()]).await?.as_slice() {
        [embedding] => embedding.literal(),
        other => {
            return Err(rejected(MISCOUNTED, other.len()));
        }
    };
    let mut tx = auth.scoped(None).await?;
    // Every branch selects only this build's corpus and embedding model.
    let rows = sqlx::query(
        "WITH semantic AS (
           SELECT key, row_number() OVER (ORDER BY embedding <=> $1::vector, key) AS rank
           FROM agent_passages WHERE key = ANY($2)
           ORDER BY embedding <=> $1::vector, key LIMIT 24
         ), lexical AS (
           SELECT key, row_number() OVER (
               ORDER BY ts_rank(tsv, plainto_tsquery('simple', $3)) DESC, key
             ) AS rank
           FROM agent_passages WHERE key = ANY($2) AND tsv @@ plainto_tsquery('simple', $3)
           ORDER BY ts_rank(tsv, plainto_tsquery('simple', $3)) DESC, key LIMIT 24
         ), ranked AS (
           SELECT key, 1.0 / (60 + rank) AS score FROM semantic
           UNION ALL SELECT key, 1.0 / (60 + rank) AS score FROM lexical
         )
         SELECT p.title, p.url, p.body FROM ranked r JOIN agent_passages p USING (key)
         GROUP BY p.key ORDER BY sum(r.score) DESC, p.key LIMIT 6",
    )
    .bind(embedding)
    .bind(&keys)
    .bind(question)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    let found = rows
        .into_iter()
        .map(|r| {
            Ok(Retrieved {
                source: Source {
                    title: r.try_get("title").map_err(internal)?,
                    url: r.try_get("url").map_err(internal)?,
                },
                text: r.try_get("body").map_err(internal)?,
            })
        })
        .collect::<Result<_, Error>>()?;
    tx.commit().await.map_err(internal)?;
    Ok(found)
}

fn passages<'a>(documents: &'a [Document], model: &str) -> Result<Vec<Passage<'a>>, Error> {
    let mut out = Vec::new();
    let mut size = 0usize;
    let mut budget = |bytes| {
        size += bytes;
        if size > MAX_CORPUS_BYTES {
            return Err(rejected("the documentation is larger than 16 MiB", size));
        }
        Ok(())
    };
    for doc in documents {
        let metadata = doc.title.len() + doc.url.len();
        budget(doc.text.len() + metadata)?;
        let nonblank = chunks(&doc.text, MAX_CHARS).filter(|text| !text.trim().is_empty());
        for (index, text) in nonblank.enumerate() {
            if index > 0 {
                // Each indexed passage repeats the document's metadata.
                budget(metadata)?;
            }
            let mut hash = Sha256::new();
            for field in [model, &doc.title, &doc.url, text] {
                hash.update(field.len().to_le_bytes());
                hash.update(field.as_bytes());
            }
            out.push(Passage {
                key: hash.finalize().into(),
                title: &doc.title,
                url: &doc.url,
                text,
            });
            if out.len() > MAX_PASSAGES {
                return Err(rejected(
                    "the documentation splits into more than 1,000 passages",
                    out.len(),
                ));
            }
        }
    }
    Ok(out)
}

/// `text` in slices of at most `max` characters.
fn chunks(text: &str, max: usize) -> impl Iterator<Item = &str> {
    let mut rest = text;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let end = rest
            .char_indices()
            .nth(max)
            .map_or(rest.len(), |(at, _)| at);
        let (chunk, tail) = rest.split_at(end);
        rest = tail;
        Some(chunk)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unicode_passages_stay_bounded_and_model_changes_invalidate_cache() {
        let docs = [Document {
            title: "Docs".into(),
            url: "/docs".into(),
            text: "界".repeat(MAX_CHARS + 1),
        }];
        let a = passages(&docs, "model-a").unwrap();
        assert_eq!(a.len(), 2);
        assert_eq!(a[0].text.chars().count(), MAX_CHARS);
        assert_eq!(a[1].text, "界");
        assert_ne!(a[0].key, passages(&docs, "model-b").unwrap()[0].key);
    }

    #[test]
    fn an_oversized_corpus_is_refused() {
        let page = |text: String| Document {
            title: "Docs".into(),
            url: "/docs".into(),
            text,
        };
        assert!(passages(&[page("a".repeat(MAX_CORPUS_BYTES + 1))], "m").is_err());
        for doc in [
            Document {
                title: "a".repeat(MAX_CORPUS_BYTES),
                ..page("x".into())
            },
            Document {
                url: "a".repeat(MAX_CORPUS_BYTES),
                ..page("x".into())
            },
            Document {
                title: "a".repeat(MAX_CORPUS_BYTES / 2),
                ..page("x".repeat(MAX_CHARS + 1))
            },
        ] {
            assert!(passages(&[doc], "m").is_err());
        }
        let many: Vec<_> = (0..=MAX_PASSAGES)
            .map(|i| page(format!("page {i}")))
            .collect();
        assert!(passages(&many, "m").is_err());
        assert_eq!(passages(&many[1..], "m").unwrap().len(), MAX_PASSAGES);
    }
}
