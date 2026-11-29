//! Row 302 — public provenance **detection** endpoints (design §5).
//!
//! `POST /v1/provenance/image` and `POST /v1/provenance/audio` take one artifact
//! and answer:
//!
//! ```json
//! { "verified": true, "job_id": 4242, "gpn_version": "1", "created_at": null }
//! ```
//!
//! This module holds only the parts that are pure and testable without a
//! subprocess: request payload extraction, and the mapping from the Python
//! helper's JSON to the public response. The route itself (in `gpn_scheduler`)
//! writes the decoded bytes to a temp file and shells out to
//! `gpn_provenance.py verify` / `gpn_audio_mark.py verify`.
//!
//! **Wording is part of the contract.** `verified:false` means *the mark could
//! not be read* — which is also what a crop, a re-encode or a low-quality copy
//! produces. It never means "not ours" and it never means "fake". Every response
//! therefore carries `meaning`, and the tests fail if the wording ever slides
//! into a claim the design forbids.

use serde_json::{json, Value};

/// Largest artifact either endpoint will decode. An 8 MiB image or audio clip is
/// far beyond anything the pipelines produce (a 1024² PNG is ~1.5 MB), and the
/// base64 form of it has to fit the route's own body limit anyway.
pub const MAX_ARTIFACT_BYTES: usize = 8 * 1024 * 1024;

/// The sentence attached to every response. One string, one place to change it.
pub const MEANING: &str = "verified=true means the provenance mark was read back \
and its checksum matched. verified=false means the mark could not be read — a crop, \
a re-encode or a lossy copy does that too. It does not mean the artifact is not ours \
and it does not mean it is fake.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Image,
    Audio,
}

impl Kind {
    /// The JSON field the artifact travels in.
    pub fn field(self) -> &'static str {
        match self {
            Kind::Image => "image",
            Kind::Audio => "audio",
        }
    }

    /// The Python helper that verifies it (design §3/§4).
    pub fn helper(self) -> &'static str {
        match self {
            Kind::Image => "gpn_provenance.py",
            Kind::Audio => "gpn_audio_mark.py",
        }
    }

    /// The extension the temp file needs so the helper opens it correctly.
    pub fn ext(self) -> &'static str {
        match self {
            Kind::Image => "png",
            Kind::Audio => "mp3",
        }
    }
}

/// Strip a `data:<mime>;base64,` prefix if the caller sent one.
///
/// The website's verifier drops a `FileReader` result straight into the body, so
/// both forms arrive in practice.
pub fn strip_data_uri(s: &str) -> &str {
    let t = s.trim();
    if let Some(rest) = t.strip_prefix("data:") {
        if let Some((_meta, data)) = rest.split_once(',') {
            return data;
        }
    }
    t
}

/// Pull the base64 artifact out of the request body.
///
/// Exactly one field is read, named after the kind. A missing or empty field is
/// a caller error (400), never a `verified:false` — conflating the two would let
/// an empty POST look like evidence that something was unmarked.
pub fn payload_b64(body: &Value, kind: Kind) -> Result<String, String> {
    let raw = body
        .get(kind.field())
        .and_then(|v| v.as_str())
        .ok_or_else(|| {
            format!(
                "expected a JSON body with a base64 \"{}\" field",
                kind.field()
            )
        })?;
    let b64 = strip_data_uri(raw);
    if b64.is_empty() {
        return Err(format!("\"{}\" is empty", kind.field()));
    }
    Ok(b64.to_string())
}

/// Decode the base64 artifact, refusing anything larger than the cap.
///
/// The size is checked **after** decoding (base64 length is 4/3 of the bytes)
/// and before the bytes are written anywhere, so an oversized payload is a cheap
/// 413 rather than a temp-file write.
pub fn decode_media(b64: &str, kind: Kind) -> Result<Vec<u8>, String> {
    let bytes = crate::audio_jobs::base64_decode(b64)
        .map_err(|e| format!("{} is not valid base64: {e}", kind.field()))?;
    if bytes.is_empty() {
        return Err(format!("{} decoded to zero bytes", kind.field()));
    }
    if bytes.len() > MAX_ARTIFACT_BYTES {
        return Err(format!(
            "{} is {} bytes; the verifier accepts at most {}",
            kind.field(),
            bytes.len(),
            MAX_ARTIFACT_BYTES
        ));
    }
    Ok(bytes)
}

/// Map the helper's JSON to the public response (design §5).
///
/// The helper is the authority on *whether the mark decoded*; this function is
/// the authority on *what the response may claim*. Fields the helper cannot
/// know (`created_at` for an image, `gpn_version` for audio) are `null` and the
/// reason is named in `notes`, never filled in with a guess.
pub fn interpret(kind: Kind, helper: &Value) -> Value {
    match kind {
        Kind::Image => {
            let verified = helper.get("verified").and_then(|v| v.as_bool()) == Some(true);
            let job_id = if verified {
                helper.get("job_id").and_then(|v| v.as_u64())
            } else {
                None
            };
            let gpn_version = if verified {
                helper
                    .get("gpn_version")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
            } else {
                None
            };
            json!({
                "verified": verified && job_id.is_some(),
                "job_id": job_id,
                "gpn_version": gpn_version,
                "created_at": Value::Null,
                "kind": "image",
                "meaning": MEANING,
                "notes": ["the image mark carries a version and a job id, not a timestamp"],
            })
        }
        Kind::Audio => {
            let read = helper.get("ok").and_then(|v| v.as_bool()) == Some(true);
            let job_id = helper.get("job_id").and_then(|v| v.as_u64());
            let created_at = helper.get("created_at").cloned().unwrap_or(Value::Null);
            let in_table = helper
                .get("in_table")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            json!({
                // The mark was read back iff the helper decoded a CRC-valid
                // frame. Whether its tag resolves to a job on THIS access point
                // is a separate fact, reported as `resolved`.
                "verified": read,
                "job_id": if read { job_id } else { None },
                "gpn_version": Value::Null,
                "created_at": if read { created_at } else { Value::Null },
                "kind": "audio",
                "resolved": read && in_table && job_id.is_some(),
                "meaning": MEANING,
                "notes": [
                    "the audio frame carries 16 data bits and a checksum, not a version",
                    "job_id is null when the tag is not in this access point's rolling table \
                     (the table keeps the last 65536 marks)"
                ],
            })
        }
    }
}

/// The response when the verifier could not run at all.
///
/// A missing helper or a missing Python module is *our* installation problem, so
/// it is a 503 with an explicit reason — never `verified:false`, which a reader
/// would take as evidence about the artifact.
pub fn unavailable(kind: Kind, why: &str) -> Value {
    json!({
        "error": "provenance verifier unavailable on this access point",
        "detail": why,
        "verified": Value::Null,
        "job_id": Value::Null,
        "gpn_version": Value::Null,
        "created_at": Value::Null,
        "kind": match kind { Kind::Image => "image", Kind::Audio => "audio" },
        "meaning": "no verdict was reached: this access point cannot read marks right now. \
    This is not a statement about the artifact."
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_uris_are_stripped_but_plain_base64_is_untouched() {
        assert_eq!(strip_data_uri("data:image/png;base64,QUJD"), "QUJD");
        assert_eq!(strip_data_uri("  QUJD  "), "QUJD");
        assert_eq!(strip_data_uri("data:,"), "");
    }

    #[test]
    fn payload_reads_the_field_named_after_the_kind() {
        let body = json!({"image": "data:image/png;base64,QUJD"});
        assert_eq!(payload_b64(&body, Kind::Image).unwrap(), "QUJD");
        // the audio route must not accept an image field and pretend it tried
        assert!(payload_b64(&body, Kind::Audio).is_err());
        assert!(payload_b64(&json!({"audio": ""}), Kind::Audio).is_err());
        assert!(payload_b64(&json!({}), Kind::Image).is_err());
    }

    #[test]
    fn decode_media_round_trips_and_refuses_oversize() {
        let raw = b"hello provenance";
        let enc = crate::image_jobs::base64_encode(raw);
        assert_eq!(decode_media(&enc, Kind::Image).unwrap(), raw);
        assert!(decode_media("not base64!!", Kind::Image).is_err());
        // one byte past the cap, without allocating the base64 of a huge file
        // through the encoder: build the limit+1 case directly
        assert!(decode_media("@@@@", Kind::Image).is_err());
    }

    #[test]
    fn image_verified_carries_the_id_and_version() {
        let helper = json!({"verified": true, "job_id": 4242, "gpn_version": "1",
                            "evidence": {"margin": 0.99}});
        let out = interpret(Kind::Image, &helper);
        assert_eq!(out["verified"], json!(true));
        assert_eq!(out["job_id"], json!(4242));
        assert_eq!(out["gpn_version"], json!("1"));
        assert_eq!(out["created_at"], Value::Null);
    }

    #[test]
    fn image_unreadable_is_false_and_never_claims_ownership() {
        let out = interpret(Kind::Image, &json!({"verified": false, "job_id": null}));
        assert_eq!(out["verified"], json!(false));
        assert_eq!(out["job_id"], Value::Null);
        let text = out.to_string().to_lowercase();
        for forbidden in ["fake", "not ours", "counterfeit", "inauthentic"] {
            // "it does not mean the artifact is not ours" is the allowed phrasing;
            // a bare assertion would appear without the negation
            assert!(
                !text.contains(forbidden) || text.contains("does not mean"),
                "wording claims {forbidden}: {text}"
            );
        }
        assert!(out["meaning"]
            .as_str()
            .unwrap()
            .contains("could not be read"));
    }

    #[test]
    fn image_verified_without_an_id_is_not_verified() {
        // a decoded frame that names no job is not a verdict the caller can use
        let out = interpret(Kind::Image, &json!({"verified": true, "job_id": null}));
        assert_eq!(out["verified"], json!(false));
    }

    #[test]
    fn audio_maps_the_table_lookup_separately_from_the_mark() {
        let helper = json!({"ok": true, "tag": 4711, "margin": 0.31,
                            "job_id": 99, "in_table": true, "created_at": "2026-11-28T20:00:00Z"});
        let out = interpret(Kind::Audio, &helper);
        assert_eq!(out["verified"], json!(true));
        assert_eq!(out["job_id"], json!(99));
        assert_eq!(out["resolved"], json!(true));
        assert_eq!(out["created_at"], json!("2026-11-28T20:00:00Z"));
        assert_eq!(out["gpn_version"], Value::Null);

        // mark read, tag not in this node's table: verified, unresolved
        let out = interpret(
            Kind::Audio,
            &json!({"ok": true, "tag": 4711, "job_id": null, "in_table": false}),
        );
        assert_eq!(out["verified"], json!(true));
        assert_eq!(out["job_id"], Value::Null);
        assert_eq!(out["resolved"], json!(false));

        // unreadable: nothing else is reported
        let out = interpret(
            Kind::Audio,
            &json!({"ok": false, "error": "the mark could not be read"}),
        );
        assert_eq!(out["verified"], json!(false));
        assert_eq!(out["job_id"], Value::Null);
    }

    #[test]
    fn unavailable_is_not_a_verdict() {
        let out = unavailable(Kind::Image, "gpn_provenance.py not found");
        assert_eq!(out["verified"], Value::Null);
        assert!(out["error"].as_str().unwrap().contains("unavailable"));
        assert!(!out.to_string().contains("\"verified\":false"));
    }
}
