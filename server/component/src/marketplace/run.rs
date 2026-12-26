//! The `export` connector job: the mapping store, pushing rows, withdrawals
//! and the batch state machine.

use super::*;
use super::{allegro::*, amazon::*, shopify::*};
use crate::attricat::host::{attricat as catalog, clock};

pub(super) fn commit(
    target: &Target,
    record_id: &str,
    lease: Option<&Value>,
    update: Value,
) -> Result<Value, Failure> {
    let mut request = update;
    request["connection"] = json!(target.connection);
    request["record_id"] = json!(record_id);
    if let Some(lease) = lease {
        request["lease_token"] = lease.clone();
    }
    call("mappings.commit.v1", request).map_err(|error| {
        // Another worker holds the record; try again after its lease.
        if error.contains("leased by another worker") {
            retry(error, Some(5000))
        } else {
            fault(error)
        }
    })
}

pub(super) fn release(target: &Target, record_id: &str, lease: &Value) {
    let _ = call(
        "mappings.release.v1",
        json!({"connection": target.connection, "record_id": record_id, "lease_token": lease}),
    );
}

/// Records a push result. Returns whether the batch should stop and wait.
pub(super) fn record_push(
    target: &Target,
    listing: &Listing,
    hash: &str,
    lease: &Value,
    pushed: Pushed,
    checkpoint: &mut Value,
) -> Result<Option<u64>, Failure> {
    let count = |checkpoint: &mut Value, name: &str| {
        let value = checkpoint["stats"][name].as_u64().unwrap_or(0) + 1;
        checkpoint["stats"][name] = json!(value);
    };
    match pushed {
        Pushed::Synced {
            external_id,
            external_ids,
        } => {
            commit(
                target,
                &listing.record_id,
                Some(lease),
                json!({
                    "status": "synced",
                    "record_revision": listing.revision,
                    "external_id": external_id,
                    "external_ids": external_ids,
                    "content_hash": hash,
                }),
            )?;
            count(checkpoint, "synced");
        }
        Pushed::Rejected { code, message } => {
            log(&format!("{} rejected: {code}", listing.sku));
            commit(
                target,
                &listing.record_id,
                Some(lease),
                json!({
                    "status": "rejected",
                    "record_revision": listing.revision,
                    "error": {"code": code, "message": message},
                }),
            )?;
            count(checkpoint, "rejected");
        }
        Pushed::Pending { operation } => {
            let mut pending = checkpoint["pending"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            pending.push(json!({
                "record_id": listing.record_id,
                "revision": listing.revision,
                "sku": listing.sku,
                "hash": hash,
                "lease": lease,
                "operation": operation,
            }));
            checkpoint["pending"] = Value::Array(pending);
            count(checkpoint, "submitted");
        }
        Pushed::Throttled(after) => {
            release(target, &listing.record_id, lease);
            count(checkpoint, "throttled");
            return Ok(Some(after));
        }
        Pushed::Uncertain => {
            commit(
                target,
                &listing.record_id,
                Some(lease),
                json!({
                    "status": "uncertain",
                    "record_revision": listing.revision,
                    "error": {"code": "uncertain", "message": "the destination may or may not have the change"},
                }),
            )?;
            count(checkpoint, "uncertain");
        }
    }
    Ok(None)
}

/// Pushes one connector row unless the destination already has it.
pub(super) fn export_row(
    target: &Target,
    row: &Value,
    feed: bool,
    checkpoint: &mut Value,
) -> Result<Option<u64>, Failure> {
    let listing = Listing::from_row(row);
    let begin = call(
        "mappings.begin.v1",
        json!({"connection": target.connection, "record_id": listing.record_id, "record_revision": listing.revision, "lease_ms": LEASE_MS}),
    )
    .map_err(fault)?;
    let count = |checkpoint: &mut Value, name: &str| {
        let value = checkpoint["stats"][name].as_u64().unwrap_or(0) + 1;
        checkpoint["stats"][name] = json!(value);
    };
    match begin["outcome"].as_str() {
        Some("proceed") => {}
        Some("stale") => {
            count(checkpoint, "stale");
            return Ok(None);
        }
        _ => {
            count(checkpoint, "busy");
            return Ok(None);
        }
    }
    let lease = begin["lease_token"].clone();
    let mapping = &begin["mapping"];
    let hash = content_hash(&listing.summary());
    let issues = listing.issues(target.marketplace);
    if listing.sku.is_empty() {
        return record_push(
            target,
            &listing,
            &hash,
            &lease,
            Pushed::Rejected {
                code: "missing_sku".into(),
                message: issues.join("; "),
            },
            checkpoint,
        );
    }
    // Unchanged content needs no push; only the revision moves on.
    if mapping["content_hash"].as_str() == Some(hash.as_str()) && mapping["status"] != "uncertain" {
        commit(
            target,
            &listing.record_id,
            Some(&lease),
            json!({"status": "synced", "record_revision": listing.revision}),
        )?;
        count(checkpoint, "unchanged");
        return Ok(None);
    }
    // An uncertain earlier push is reconciled before pushing again, since
    // Amazon and Allegro have no idempotency keys.
    if mapping["status"] == "uncertain" {
        let found = match target.marketplace {
            Marketplace::Amazon => {
                amazon_exists(target, &listing.sku)?.then(|| listing.sku.clone())
            }
            Marketplace::Allegro => allegro_lookup(target, &listing.sku)?,
            Marketplace::Shopify => None,
        };
        if let Some(external_id) = found {
            count(checkpoint, "reconciled");
            if target.marketplace == Marketplace::Allegro {
                return record_push(
                    target,
                    &listing,
                    &hash,
                    &lease,
                    Pushed::Synced {
                        external_ids: json!({"offer": external_id}),
                        external_id,
                    },
                    checkpoint,
                );
            }
        }
    }
    if feed && target.marketplace == Marketplace::Amazon {
        return feed_row(target, &listing, &hash, &lease, checkpoint);
    }
    let pushed = match target.marketplace {
        Marketplace::Shopify => shopify_push(target, &listing),
        Marketplace::Amazon => amazon_push(target, &listing),
        Marketplace::Allegro => allegro_submit(target, &listing, mapping["external_id"].as_str()),
    };
    match pushed {
        Ok(pushed) => record_push(target, &listing, &hash, &lease, pushed, checkpoint),
        // A failed batch is retried: let the retry take the record again.
        Err(failure) => {
            release(target, &listing.record_id, &lease);
            Err(failure)
        }
    }
}

// ---- withdrawals ---------------------------------------------------------------

/// Causes that only withdrew a record's approval: nobody took it down, so the
/// last approved version stays live until the record is published again.
const APPROVAL_LAPSED_CAUSES: [&str; 2] = ["record_changed", "context_changed"];

/// Whether a withdrawn-feed item leaves the destination. Any other cause, and
/// none at all (an older host), takes the item down.
fn takes_down(item: &Value) -> bool {
    !item["cause"]
        .as_str()
        .is_some_and(|cause| APPROVAL_LAPSED_CAUSES.contains(&cause))
}

/// Closes out records withdrawn from the channel. The feed cursor persists
/// per connection, job and channel (a job runs once per channel), so later
/// runs continue where this one stopped.
pub(super) fn withdraw_batch(
    target: &Target,
    scope: &Value,
    checkpoint: &mut Value,
) -> Result<bool, Failure> {
    let key = format!(
        "withdrawn-cursor:{}:{}:{}",
        target.connection,
        scope["job_id"].as_str().unwrap_or_default(),
        scope["channel_id"].as_str().unwrap_or_default()
    );
    if checkpoint["withdrawn_cursor"].is_null() {
        let stored = call("storage.get.v1", json!({"key": key})).map_err(fault)?;
        checkpoint["withdrawn_cursor"] = stored["value"].clone();
    }
    let cursor = checkpoint["withdrawn_cursor"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let page = parse(&catalog::withdrawn(&cursor, 50).map_err(fault)?).map_err(fault)?;
    for item in page["records"].as_array().into_iter().flatten() {
        if !takes_down(item) {
            continue;
        }
        let record_id = item["record_id"].as_str().unwrap_or_default();
        let mapping = call(
            "mappings.get.v1",
            json!({"connection": target.connection, "record_id": record_id}),
        )
        .map_err(fault)?["mapping"]
            .clone();
        if mapping.is_null() || mapping["status"] == "withdrawn" {
            continue;
        }
        match target.marketplace {
            Marketplace::Shopify => shopify_withdraw(target, &mapping)?,
            Marketplace::Amazon => amazon_withdraw(target, &mapping)?,
            Marketplace::Allegro => allegro_withdraw(target, &mapping)?,
        }
        commit(
            target,
            record_id,
            None,
            json!({"status": "withdrawn", "record_revision": item["record_revision"]}),
        )?;
        let value = checkpoint["stats"]["withdrawn"].as_u64().unwrap_or(0) + 1;
        checkpoint["stats"]["withdrawn"] = json!(value);
    }
    checkpoint["withdrawn_cursor"] = page["next_cursor"].clone();
    call(
        "storage.set.v1",
        json!({"key": key, "value": page["next_cursor"]}),
    )
    .map_err(fault)?;
    Ok(page["more"] != json!(true))
}

// ---- the export operation ------------------------------------------------------

pub(super) fn progress(checkpoint: &Value) -> String {
    let stats = &checkpoint["stats"];
    let get = |name: &str| stats[name].as_u64().unwrap_or(0);
    json!({
        "completed": get("synced") + get("rejected") + get("unchanged") + get("stale") + get("withdrawn"),
        "outcome": {
            "succeeded": get("synced") + get("withdrawn"),
            "failed": get("rejected") + get("uncertain"),
            "skipped": get("unchanged") + get("stale") + get("busy"),
        },
        "stats": stats,
        "phase": checkpoint["phase"],
    })
    .to_string()
}

pub(super) fn outcome(checkpoint: Value, done: bool, resume_after_ms: Option<u64>) -> BatchOutcome {
    BatchOutcome {
        progress: progress(&checkpoint),
        checkpoint: checkpoint.to_string(),
        done,
        resume_after_ms,
    }
}

pub(super) fn process(request: &OperationRequest) -> Result<BatchOutcome, Failure> {
    let mut checkpoint = parse(&request.checkpoint).map_err(fault)?;
    let input = parse(&request.input).map_err(fault)?;
    let scope = call("connector.scope.v1", json!({})).map_err(fault)?;
    let connection = scope["connection"]
        .as_str()
        .ok_or_else(|| fault("export jobs need a connection"))?;
    let target = Target::load(connection).map_err(fault)?;
    let feed = input["feed"] == json!(true) && target.marketplace == Marketplace::Amazon;
    if checkpoint["phase"].is_null() {
        checkpoint["phase"] = json!("rows");
        checkpoint["run"] = json!(request.run_id);
        checkpoint["mode"] = scope["mode"].clone();
        checkpoint["started_at"] = json!(clock::now().seconds);
        checkpoint["stats"] = json!({});
    }
    match checkpoint["phase"].as_str().unwrap_or("rows") {
        "rows" => {
            let cursor = checkpoint["cursor"].as_str().unwrap_or_default().to_owned();
            let page = parse(
                &catalog::page_v2(
                    &json!({"cursor": cursor, "limit": PAGE_LIMIT, "expand": ["variants"]})
                        .to_string(),
                )
                .map_err(fault)?,
            )
            .map_err(fault)?;
            for row in page["rows"].as_array().into_iter().flatten() {
                if let Some(after) = export_row(&target, row, feed, &mut checkpoint)? {
                    // Throttled: keep the cursor, defer, and redo the rest.
                    if feed {
                        flush_feed(&target, &request.batch_key, &mut checkpoint, false)?;
                    }
                    return Ok(outcome(checkpoint, false, Some(after)));
                }
            }
            if feed {
                flush_feed(&target, &request.batch_key, &mut checkpoint, false)?;
            }
            match page["next_cursor"].as_str() {
                Some(next) => checkpoint["cursor"] = json!(next),
                None => {
                    checkpoint["phase"] = json!(if feed {
                        "feed_submit"
                    } else if checkpoint["pending"]
                        .as_array()
                        .is_some_and(|pending| !pending.is_empty())
                    {
                        "poll"
                    } else {
                        "withdrawn"
                    });
                }
            }
            Ok(outcome(checkpoint, false, None))
        }
        "feed_submit" => {
            match submit_feed(&target, request, &mut checkpoint)? {
                Some(feed_id) => {
                    checkpoint["feed_id"] = json!(feed_id);
                    checkpoint["phase"] = json!("feed_poll");
                    // Amazon processes feeds asynchronously: come back later.
                    Ok(outcome(checkpoint, false, Some(1000)))
                }
                None => {
                    checkpoint["phase"] = json!("withdrawn");
                    Ok(outcome(checkpoint, false, None))
                }
            }
        }
        "feed_poll" => {
            let feed_id = checkpoint["feed_id"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let polls = checkpoint["feed_polls"].as_u64().unwrap_or(0) + 1;
            checkpoint["feed_polls"] = json!(polls);
            if finish_feed(&target, &feed_id, &request.run_id, &mut checkpoint)? {
                checkpoint["phase"] = json!("withdrawn");
                Ok(outcome(checkpoint, false, None))
            } else {
                Ok(outcome(checkpoint, false, Some(1000)))
            }
        }
        "poll" => {
            let pending = checkpoint["pending"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            let mut waiting = Vec::new();
            let mut after = 1000;
            for item in pending {
                match allegro_poll(&target, &item["operation"])? {
                    None => {
                        after = after.max(item["operation"]["after_ms"].as_u64().unwrap_or(1000));
                        waiting.push(item);
                    }
                    Some(pushed) => {
                        let listing = Listing {
                            record_id: item["record_id"].as_str().unwrap_or_default().into(),
                            revision: item["revision"].as_i64().unwrap_or(0),
                            sku: item["sku"].as_str().unwrap_or_default().into(),
                            title: String::new(),
                            description: String::new(),
                            price: None,
                            images: Vec::new(),
                            variants: Vec::new(),
                        };
                        record_push(
                            &target,
                            &listing,
                            item["hash"].as_str().unwrap_or_default(),
                            &item["lease"],
                            pushed,
                            &mut checkpoint,
                        )?;
                    }
                }
            }
            let polls = checkpoint["polls"].as_u64().unwrap_or(0) + 1;
            checkpoint["polls"] = json!(polls);
            let done = waiting.is_empty();
            checkpoint["pending"] = Value::Array(waiting);
            if done {
                checkpoint["phase"] = json!("withdrawn");
                Ok(outcome(checkpoint, false, None))
            } else {
                // Offer commands are asynchronous: wait instead of spinning.
                Ok(outcome(checkpoint, false, Some(after)))
            }
        }
        _ => {
            let done = withdraw_batch(&target, &scope, &mut checkpoint)?;
            Ok(outcome(checkpoint, done, None))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_lapsed_approval_keeps_an_item_live() {
        for cause in ["record_changed", "context_changed"] {
            assert!(!takes_down(&json!({"cause": cause})), "{cause}");
        }
        for cause in ["manual", "checks_failed", "record_deleted", "later_cause"] {
            assert!(takes_down(&json!({"cause": cause})), "{cause}");
        }
        assert!(takes_down(&json!({"cause": null})));
        assert!(takes_down(&json!({"reason": "unpublished"})));
    }
}
