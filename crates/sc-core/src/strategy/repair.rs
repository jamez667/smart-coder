//! Salvage: recovering a real tool call from a broken model reply.
//!
//! These are the harness's answer to the single largest live failure class — a
//! small model emitting JSON whose string arguments carry raw multi-line code, so
//! the reply either never parses or one argument swallows the next. Each helper
//! fires only after the strict path has already failed, so a well-formed call
//! never touches this code.

use sc_tools::{ToolRegistry, ValidatedCall};

use crate::text::{
    escape_raw_control_chars_in_strings, extract_all_json_objects, fenced_code_block,
    quoted_value_after, split_on_new_str, structural_closing_quote, unescape_json_string_lenient,
    value_start_after,
};

use super::error::RepairError;

/// Whether a validated call has been SWALLOWED / RUN-ON: one of its string arguments contains an
/// embedded tool-call OR edit-key marker, meaning the model's broken quoting let this arg's value
/// absorb the NEXT argument or a following call. Such content is corrupt and must not be written to
/// a file — otherwise raw JSON like `…};","old_str":"use …` lands in the source (observed live
/// 2026-07-21: `ship_render.rs` got a `new_str` that ran on into a second `old_str`, corrupting the
/// import block and breaking the build).
///
/// Detects two shapes:
/// * an embedded `"tool":` — a following call swallowed into this arg (the original case), and
/// * an embedded edit-key marker like `","old_str":` / `","new_str":` / `","content":` — the arg's
///   value ran past its closing quote into the NEXT key. A legitimate code edit never contains a
///   `"` immediately followed by one of these JSON keys and a `:`.
pub(super) fn looks_swallowed(call: &ValidatedCall) -> bool {
    ["old_str", "new_str", "new_text", "content", "command"]
        .iter()
        .filter_map(|k| call.str(k))
        .any(value_is_runon)
}

/// Whether a single string argument value is corrupt: it embeds a following tool call (`"tool":`)
/// or ran on into the NEXT JSON key (`","old_str":`, `","new_str":`, …). Shared by
/// [`looks_swallowed`] and [`recover_swallowed_call`] so recovery can't resurrect a run-on value.
fn value_is_runon(v: &str) -> bool {
    const RUNON: [&str; 5] = [
        "\",\"old_str\":",
        "\",\"new_str\":",
        "\",\"new_text\":",
        "\",\"content\":",
        "\",\"path\":",
    ];
    v.contains("\"tool\":") || v.contains("\"tool\" :") || RUNON.iter().any(|m| v.contains(m))
}

/// Recover the REAL tool call from a swallowed reply: the model narrated an illustration whose
/// unterminated string absorbed the real call, so the real, complete `{"tool":…}` sits LATER in
/// the raw text. Take the LAST balanced `{"tool":…}` object and parse it — that's the one the
/// model actually finished writing. Returns the parsed JSON value, or `None` if none parses.
pub(super) fn recover_swallowed_call(raw: &str) -> Option<serde_json::Value> {
    // Find every `{"tool"` start and try the balanced object from each; keep the LAST that
    // parses AND is not itself swallowed (its string args carry no embedded `"tool":`).
    let mut best: Option<serde_json::Value> = None;
    let mut search_from = 0;
    while let Some(rel) = raw[search_from..].find("{\"tool\"") {
        let start = search_from + rel;
        if let Some(obj) = extract_all_json_objects(&raw[start..]).into_iter().next() {
            let parsed = serde_json::from_str::<serde_json::Value>(obj)
                .or_else(|_| serde_json::from_str(&escape_raw_control_chars_in_strings(obj)))
                .ok();
            if let Some(v) = parsed {
                // Skip a candidate that is itself corrupt — its args embed another call (`"tool":`)
                // or run on into the next key (`","old_str":` …). Reuses the same detection as
                // `looks_swallowed` so a run-on value can't be resurrected here.
                let self_swallowed = ["old_str", "new_str", "new_text", "content", "command"]
                    .iter()
                    .any(|k| {
                        v.get(k)
                            .and_then(|x| x.as_str())
                            .is_some_and(value_is_runon)
                    });
                if !self_swallowed {
                    best = Some(v);
                }
            }
        }
        search_from = start + "{\"tool\"".len();
    }
    best
}

/// Parse + validate every JSON object in a model turn (tolerating raw control chars). Shared
/// by [`ParseRepair::extract`] (picks one) and [`extract_write_batch`] (takes a safe run).
/// Returns the valid calls in emission order plus the most specific error seen (for repair).
pub(super) fn validated_calls(
    raw: &str,
    registry: &ToolRegistry,
) -> (Vec<ValidatedCall>, Option<RepairError>) {
    let mut valid: Vec<ValidatedCall> = Vec::new();
    let mut last_err: Option<RepairError> = None;
    for json in extract_all_json_objects(raw) {
        // Ignore an incidental `{...}` that isn't a tool call — when a model "thinks out loud"
        // it embeds Python dicts / JSON examples in prose (e.g. `{'n': 5}`), and grabbing the
        // FIRST brace block made the harness try to parse that as the tool call ("key must be a
        // string"). A real tool call always has a `"tool"` key; require it before parsing.
        if !json.contains("\"tool\"") {
            continue;
        }
        let value: serde_json::Value = match serde_json::from_str(json)
            .or_else(|_| serde_json::from_str(&escape_raw_control_chars_in_strings(json)))
        {
            Ok(v) => v,
            Err(e) => {
                last_err = Some(RepairError::BadJson(e.to_string()));
                continue;
            }
        };
        match registry.validate(&value) {
            Ok(call) => valid.push(call),
            Err(e) => last_err = Some(RepairError::Invalid(e)),
        }
    }
    (valid, last_err)
}

/// The leading run of **distinct-path whole-file writes** a model batched into one turn —
/// the safe-to-execute-in-sequence prefix (thread 3). qwen3-coder-30b emits the entire
/// solution as 20-40 tool calls in ONE turn and the loop ran just the first, discarding the
/// rest. Creating several DIFFERENT files in a row is order-independent and needs no
/// observe→react between them, so we can apply them all. The batch is strictly gated — it
/// stops at the FIRST call that is anything other than a `create_file`/`write_file` to a
/// **new** path:
///
///   - `edit_file` (anchored — needs the file's current state),
///   - a second write to a path already in the batch (the model is revising — react first),
///   - `run_verification`/`run_command`/`finish`/`read_file`/anything else (needs the result).
///
/// Returns the ordered batch (length ≥ 0). The caller still dispatches the FIRST call through
/// the normal single-action path; this only says which *additional* leading writes are safe to
/// pre-apply. An empty/length-1 result means "no batching — behave exactly as before".
pub fn extract_write_batch(raw: &str, registry: &ToolRegistry) -> Vec<ValidatedCall> {
    let (valid, _) = validated_calls(raw, registry);
    let mut seen_paths: Vec<String> = Vec::new();
    let mut batch: Vec<ValidatedCall> = Vec::new();
    for call in valid {
        let is_whole_file_write = call.name == "write_file" || call.name == "create_file";
        if !is_whole_file_write {
            break; // gate: anything but a whole-file write ends the safe run
        }
        let Some(path) = call.str("path").map(str::to_string) else {
            break;
        };
        if seen_paths.contains(&path) {
            break; // gate: a re-write of a path already in the batch — react first
        }
        seen_paths.push(path);
        batch.push(call);
    }
    batch
}

/// Tools that change the workspace or end the run. When a model batches several calls
/// in one turn (e.g. `read → create → verify → finish`), the leading reads are it
/// re-confirming context; the call that actually *makes progress* is the first of
/// these. The loop preserves observe-react by running just that one and feeding back.
pub(super) fn is_progress_tool(name: &str) -> bool {
    matches!(
        name,
        "edit_file" | "create_file" | "write_file" | "run_command" | "run_verification" | "finish"
    )
}

/// Recover a `write_file` from a model that replied with a fenced CODE BLOCK instead of a
/// tool call. Despite `/no_think`, qwen3-coder-30b often "thinks out loud" and writes the
/// file as ```python ... ``` — its natural format — which the JSON extractor rejects, costing
/// a turn (observed: a per-file step burned its whole budget this way). When the loop knows
/// the single file the step is writing (`default_path`, the focus file) and the reply has a
/// code fence, synthesize the `write_file(default_path, <block contents>)` call. Only the loop
/// calls this, as a fallback after `extract` errors — the happy path is untouched.
pub fn extract_markdown_write(
    raw: &str,
    default_path: &str,
    registry: &ToolRegistry,
) -> Option<ValidatedCall> {
    let body = fenced_code_block(raw)?;
    if body.trim().is_empty() {
        return None;
    }
    let mut obj = serde_json::Map::new();
    obj.insert(
        "tool".to_string(),
        serde_json::Value::String("write_file".to_string()),
    );
    obj.insert(
        "path".to_string(),
        serde_json::Value::String(default_path.to_string()),
    );
    obj.insert("content".to_string(), serde_json::Value::String(body));
    registry.validate(&serde_json::Value::Object(obj)).ok()
}

/// Key-aware recovery for a `write_file`/`create_file` call whose `content` body broke
/// strict JSON parsing (an unescaped inner `"` from a Python `"""docstring"""`, an inner `}`
/// from code, etc.). Rather than parse the malformed JSON, pull the fields out by KEY: `path` is
/// itself well-formed, and everything from after `"content":"` to the value's real closing quote
/// — the last unescaped `"` at a structural boundary, see [`structural_closing_quote`] — is taken
/// as the LITERAL file body. Returns a rebuilt JSON object (serde re-escapes the body correctly)
/// for the normal validation path, or `None` if the shape doesn't match (so non-file calls fall
/// through to the existing error).
///
/// Key order is not assumed. This used to bound the body with a blind `rfind('"')`, which is only
/// correct when `content` is the LAST key; Mellum emits it FIRST and the rest of the envelope was
/// being spliced into the file as source.
pub(super) fn repair_file_content_call(raw: &str) -> Option<serde_json::Value> {
    // Identify a file-content tool. Accept either order of quoting/spacing a model emits.
    let tool = ["write_file", "create_file"]
        .into_iter()
        .find(|t| raw.contains(&format!("\"{t}\"")))?;

    // `path`: a well-formed `"path":"<...>"` — read the first quoted value after the key.
    let path = quoted_value_after(raw, "\"path\"")?;

    // `content`: take everything after the opening quote of its value up to the value's real
    // closing quote — the LAST unescaped `"` that sits at a structural boundary (followed only by
    // whitespace and then `,` or `}`). Key order is NOT assumed: this is right whether the model
    // put `content` last (the original case) or first, as Mellum does.
    let key_pos = raw.find("\"content\"")?;
    let after_key = &raw[key_pos + "\"content\"".len()..];
    // Skip `:` and whitespace, then the opening `"`.
    let colon = after_key.find(':')?;
    let rest = &after_key[colon + 1..];
    let open_q = rest.find('"')?;
    let body_region = &rest[open_q + 1..];
    // No structurally-valid closer → give up rather than guess. This is a repair path for
    // already-malformed JSON; a wrong bound writes the JSON envelope into a source file.
    let close_rel = structural_closing_quote(body_region)?;
    let literal = &body_region[..close_rel];

    // Un-escape only the standard JSON escapes the model DID write correctly (so a properly
    // escaped `\n`/`\"` in the body becomes the real char); leave everything else literal.
    let content = unescape_json_string_lenient(literal);

    let mut obj = serde_json::Map::new();
    obj.insert(
        "tool".to_string(),
        serde_json::Value::String(tool.to_string()),
    );
    obj.insert("path".to_string(), serde_json::Value::String(path));
    obj.insert("content".to_string(), serde_json::Value::String(content));
    Some(serde_json::Value::Object(obj))
}

/// Whether `raw` holds at least one tool call that parses as a COMPLETE JSON object, with no
/// repair rung needed. A reply cut off at the length cap mid-call has none; anything the repair
/// ladder reads out of it is a guess at where the cut-off strings end.
pub fn has_complete_call(raw: &str, registry: &ToolRegistry) -> bool {
    !validated_calls(raw, registry).0.is_empty()
}

/// Whether `raw` would be recovered by the truncation salvage — i.e. it's a `write_file`/
/// `create_file` whose content was cut off mid-string, and neither strict parsing nor the
/// closed-quote repair applies. The loop uses this to steer the model to `append_file` the
/// remainder rather than re-writing (and re-truncating) the whole file. Mirrors the guard
/// order in [`ParseRepair::extract`]: only true when the earlier paths would NOT have fired.
pub fn is_truncated_write_salvage(raw: &str, registry: &ToolRegistry) -> bool {
    let (valid, _) = validated_calls(raw, registry);
    if !valid.is_empty() {
        return false; // strict parse succeeded → not a salvage
    }
    if repair_file_content_call(raw).is_some_and(|v| registry.validate(&v).is_ok()) {
        return false; // closed-quote repair handles it → not a truncation
    }
    repair_truncated_file_write(raw).is_some_and(|v| registry.validate(&v).is_ok())
}

/// Salvage a `write_file`/`create_file`/`append_file` whose `content` string was **truncated** —
/// the model's reply was cut off mid-body, so the value has no closing quote and the object never
/// closes. Distinct from [`repair_file_content_call`], which recovers a body with inner quotes but
/// a present closer; here the closer is genuinely absent (the bytes never arrived). We take the
/// entire remaining text from the content-open-quote to end-of-reply as the partial body.
///
/// The rebuilt tool preserves append semantics: a truncated `append_file` stays `append_file` (a
/// partial chunk is safe to append — it's additive, and the model continues with the NEXT chunk),
/// while `write_file`/`create_file` both rebuild as `write_file` (an idempotent overwrite; create
/// would fail "already exists" if the head landed on a prior attempt). Either way the partial
/// body lands, turning the truncation loop into forward progress.
///
/// Guard: only salvage when the content really is unterminated (a closing unescaped quote would
/// mean a proper closer exists — leave those to the parser / closed-quote repair). Requires a
/// non-trivial partial body so a bare `"content":"` cut isn't written as an empty file.
pub(super) fn repair_truncated_file_write(raw: &str) -> Option<serde_json::Value> {
    // append_file is checked first so a reply mentioning it isn't mis-tagged as write_file.
    let tool = ["append_file", "write_file", "create_file"]
        .into_iter()
        .find(|t| raw.contains(&format!("\"{t}\"")))?;
    let path = quoted_value_after(raw, "\"path\"")?;

    let key_pos = raw.find("\"content\"")?;
    let after_key = &raw[key_pos + "\"content\"".len()..];
    // Accept the JSON `:` and also a stray `=` a small model sometimes emits in its place
    // (observed live: `"content"=` on an append turn). Take whichever separator comes first.
    let sep = after_key
        .find(':')
        .into_iter()
        .chain(after_key.find('='))
        .min()?;
    let rest = &after_key[sep + 1..];
    let open_q = rest.find('"')?;
    let body_region = &rest[open_q + 1..];

    // Confirm the body is unterminated: scan for an unescaped `"` that would close the value.
    // If one exists, this isn't a truncation — defer to the parser / closed-quote repair.
    let mut escaped = false;
    for ch in body_region.chars() {
        if escaped {
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == '"' {
            return None; // a real closer exists → not truncated
        }
    }

    // The whole remaining reply is the partial content. Trim a dangling backslash that would
    // have escaped the next (never-emitted) char, then lenient-unescape the escapes that DID
    // arrive intact.
    let literal = body_region.strip_suffix('\\').unwrap_or(body_region);
    let content = unescape_json_string_lenient(literal);
    if content.trim().is_empty() {
        return None; // nothing meaningful arrived — don't write/append an empty body
    }

    // Preserve append semantics; collapse write/create to an idempotent write.
    let rebuilt = if tool == "append_file" {
        "append_file"
    } else {
        "write_file"
    };
    let mut obj = serde_json::Map::new();
    obj.insert(
        "tool".to_string(),
        serde_json::Value::String(rebuilt.to_string()),
    );
    obj.insert("path".to_string(), serde_json::Value::String(path));
    obj.insert("content".to_string(), serde_json::Value::String(content));
    Some(serde_json::Value::Object(obj))
}

/// Key-aware recovery for an `edit_file` call whose `old_str`/`new_str` bodies broke strict JSON
/// (the model put a multi-line code snippet — raw newlines, `'''` docstrings, inner `"` — into
/// those fields without escaping). Observed live: 19 of 45 captured parse failures were exactly
/// this. We can't brace-count through code, so pull the THREE values out by position: `path` is
/// well-formed and first; `old_str` runs from after its opening quote to the `","new_str":"`
/// separator; `new_str` runs from there to the final closing quote of the object. Each literal
/// is lenient-unescaped and re-inserted, so serde re-serializes it correctly for validation.
pub(super) fn repair_edit_file_call(raw: &str) -> Option<serde_json::Value> {
    if !raw.contains("\"edit_file\"") {
        return None;
    }
    let path = quoted_value_after(raw, "\"path\"")?;

    // The body region starts after `"old_str":"` and spans BOTH values, because the raw code
    // inside them is what broke the JSON and only the `","new_str":"` separator can be trusted
    // to cut them apart (see `split_on_new_str`). Its END is the structural closing quote of
    // whichever of the two values comes LAST — an unescaped `"` followed only by whitespace and
    // then `,` or `}`, with a well-formed object tail behind it.
    //
    // Same key-order defect as [`repair_file_content_call`] lived here: a blind `rfind('"')`
    // assumed the edit's bodies were the object's FINAL keys, so
    // `{"old_str":…,"new_str":…,"path":…,"tool":…}` swallowed the trailing `path`/`tool` members
    // into `new_str` and wrote the harness's own envelope into the file.
    let old_key = raw.find("\"old_str\"")?;
    let after_old = &raw[old_key + "\"old_str\"".len()..];
    let colon = after_old.find(':')?;
    let rest = &after_old[colon + 1..];
    let open_q = rest.find('"')?;
    let body_region = &rest[open_q + 1..];
    // Bound from the LAST value's own opening quote: if `new_str` follows `old_str`, the region
    // ends where `new_str`'s value ends, not where `old_str`'s does. `value_start_after` gives the
    // offset just past `"new_str":"`; anything before that is still `old_str`'s territory.
    let scan_from = value_start_after(body_region, "\"new_str\"").unwrap_or(0);
    let last_q = scan_from + structural_closing_quote(&body_region[scan_from..])?;
    let body = &body_region[..last_q];

    // Split the two values at the literal separator the model emits between them. Accept a little
    // whitespace variation around the key. If absent (only old_str present), new_str is empty.
    let (old_lit, new_lit) = split_on_new_str(body).unwrap_or((body, ""));

    let mut obj = serde_json::Map::new();
    obj.insert(
        "tool".to_string(),
        serde_json::Value::String("edit_file".to_string()),
    );
    obj.insert("path".to_string(), serde_json::Value::String(path));
    obj.insert(
        "old_str".to_string(),
        serde_json::Value::String(unescape_json_string_lenient(old_lit)),
    );
    obj.insert(
        "new_str".to_string(),
        serde_json::Value::String(unescape_json_string_lenient(new_lit)),
    );
    Some(serde_json::Value::Object(obj))
}

/// Repair a call whose NUMERIC argument carries a stray closing quote: `"limit":60"`.
///
/// Observed live three turns in a row, costing the run three steps:
/// `{"tool":"read_file","path":"…","start":130,"limit":60"}` — well-formed apart from one
/// character. The model was told `"limit":<int>` and half-applied the string quoting from
/// the arguments either side of it.
///
/// The existing repair ladder is all about string BODIES (`write_file` content, `edit_file`
/// old_str) whose inner quotes close a JSON string early. This is the opposite shape: a quote
/// where a number ends, which no amount of body-aware recovery reaches.
///
/// Deliberately narrow. Only a `"` that directly follows digits and precedes `,`/`}` is
/// removed, so it cannot touch a genuine string value or a quote inside one.
pub fn repair_stray_quote_after_number(raw: &str) -> Option<serde_json::Value> {
    let start = raw.find('{')?;
    let end = raw.rfind('}')?;
    if end <= start {
        return None;
    }
    let body = &raw[start..=end];
    let bytes = body.as_bytes();
    let mut out = String::with_capacity(body.len());
    let mut fixed = false;
    for (i, ch) in body.char_indices() {
        if ch == '"' && i > 0 {
            let prev = bytes[i - 1];
            let next = bytes[i + 1..].iter().find(|b| !b.is_ascii_whitespace());
            if prev.is_ascii_digit() && matches!(next, Some(b',') | Some(b'}')) {
                fixed = true;
                continue; // drop the stray quote
            }
        }
        out.push(ch);
    }
    if !fixed {
        return None;
    }
    serde_json::from_str(&out).ok()
}

/// Recover a call whose TOOL NAME contradicts its ARGUMENTS: the model sent a complete,
/// unambiguous call for one tool while labelling it as another.
///
/// **The harness caused this one.** Observed live: the loop told the model
/// *"STOP editing by anchor. Instead call `write_file` with `path` `pathfind.rs` and the ENTIRE
/// corrected file contents in one shot."* The model obeyed the NAME and kept its own intent,
/// emitting `{"tool":"write_file","path":"pathfind.rs","old_str":"…","new_str":"…"}` — a
/// flawless `edit_file` wearing the wrong label. Validation answered
/// `tool "write_file" has no parameter "new_str"` and the whole turn was thrown away. Rejecting
/// it teaches the model nothing: it did what it was told.
///
/// So when the arguments name a tool more precisely than the `"tool"` field does, believe the
/// arguments. Strictly:
///
/// 1. the named tool failed validation **specifically** with [`ValidationError::UnknownParam`]
///    (an argument it does not declare) — every other failure is the model getting the call
///    itself wrong, and none of them mean "you picked the wrong name";
/// 2. the argument key set (minus `tool`) identifies **exactly one** tool in the registry — it
///    supplies every required parameter of that tool and no key the tool does not declare —
///    and no OTHER registry tool also accepts it; and
/// 3. the rebuilt call validates cleanly under that tool's spec.
///
/// Any doubt and it falls through to today's error. A wrong recovery silently runs an operation
/// the model never asked for, which is far worse than losing a turn: `{path, content}` fits
/// `write_file`, `create_file` AND `append_file`, so it is refused even though "the model
/// obviously meant a write" — appending when it meant to overwrite corrupts the file.
///
/// Returns the rebuilt JSON object (carrying the RECOVERED name, so everything the loop keys off
/// `call.name` — the journal snapshot, `key_arg`, the stall-detector action hash — stays right),
/// or `None`.
///
/// [`ValidationError::UnknownParam`]: sc_tools::ValidationError::UnknownParam
pub(super) fn repair_mislabelled_tool_call(
    value: &serde_json::Value,
    registry: &ToolRegistry,
) -> Option<serde_json::Value> {
    let obj = value.as_object()?;

    // Gate 1: the ONLY failure this rung answers is "you sent an argument this tool has no
    // parameter for". A missing param, a wrong type, an empty string, an unknown tool — all of
    // those are the model getting its own chosen call wrong, and renaming the tool under it
    // would be inventing an intent the arguments do not carry.
    match registry.validate(value) {
        Err(sc_tools::ValidationError::UnknownParam { .. }) => {}
        _ => return None,
    }

    // Gate 2: the key set must identify exactly one tool. `uniquely_identified_tool` is where
    // the conservatism lives.
    let keys: Vec<&str> = obj
        .keys()
        .filter(|k| k.as_str() != "tool")
        .map(String::as_str)
        .collect();
    let recovered = uniquely_identified_tool(&keys, registry)?;

    // Gate 3: the rebuilt call must validate cleanly. The key set only proves the SHAPE fits;
    // the values still have to be the right types and non-empty.
    let mut rebuilt = obj.clone();
    rebuilt.insert(
        "tool".to_string(),
        serde_json::Value::String(recovered.to_string()),
    );
    let rebuilt = serde_json::Value::Object(rebuilt);
    registry.validate(&rebuilt).ok()?;
    Some(rebuilt)
}

/// The single registry tool whose schema `keys` fits, or `None` if none or more than one does.
///
/// "Fits" is exact in both directions: every REQUIRED parameter of the tool is present in
/// `keys`, and every key is a parameter the tool declares. That two-sided test is what makes
/// `{path, old_str, new_str}` mean `edit_file` and nothing else, while `{path}` (`read_file`,
/// `list_dir`, `profile_hotspots`) and `{path, content}` (`write_file`, `create_file`,
/// `append_file`) match several and are therefore refused.
///
/// A tool the CALL ALREADY NAMED cannot be its own recovery, and the empty key set is never a
/// recovery either — `{}` fits `run_verification` and `finish`, and even on a registry offering
/// only one of them, promoting a nameless call to `finish` would end a run on a typo.
fn uniquely_identified_tool<'a>(keys: &[&str], registry: &'a ToolRegistry) -> Option<&'a str> {
    if keys.is_empty() {
        return None;
    }
    let mut hit: Option<&str> = None;
    for spec in registry.specs() {
        let declares_every_key = keys.iter().all(|k| spec.param(k).is_some());
        let has_every_required = spec
            .params
            .iter()
            .filter(|p| p.ty.required())
            .all(|p| keys.contains(&p.name));
        if declares_every_key && has_every_required {
            if hit.is_some() {
                return None; // ambiguous — two tools accept this exact key set
            }
            hit = Some(spec.name);
        }
    }
    hit
}

/// Whether the reply's tool call was MALFORMED AT THE ENVELOPE — the JSON object itself was
/// fine, but the model wrapped it in stray structural punctuation, most often one extra closing
/// brace: `{"tool":"edit_file",…}}`.
///
/// **This is invisible to every other rung in this file, and that is the whole point.**
/// [`extract_all_json_objects`] scans for the FIRST BALANCED `{…}` and stops there, so the
/// trailing `}` is never handed to serde: the object in front of it parses cleanly on the strict
/// path, `validated_calls` returns a valid call with no error, and not one repair function below
/// runs. The harness then reports `parsed call: edit_file` as though nothing happened. Measured
/// across ten `rust-symptomatic` runs (2026-09-11): of 316 JSON-shaped replies, 84 were not valid
/// JSON, and in one run the extra brace appeared at turn 5 and persisted for all 36 remaining
/// turns — never once mentioned to the model or the eval.
///
/// So this is deliberately NOT "did a repair fire". A repair firing is a different, already-
/// visible condition; this is the silent one. It answers a narrower question: after taking every
/// balanced object out of the reply, is what remains nothing but stray JSON punctuation?
///
/// The discrimination matters, because residue alone over-fires:
///
/// * `{…}<tool_call|>{…}` — a legitimate batched turn. Residue is `<tool_call|>`, a separator,
///   not punctuation. Not a fault.
/// * `Sure:\n{…}\ndone` — prose around the call, which this harness explicitly tolerates.
///   Not a fault.
/// * `{"content":"fn go() {}"}` — braces INSIDE a string. The scan is string-aware, so they
///   are consumed with the object and leave no residue at all. Not a fault.
/// * `{…}}` — residue is exactly `}`. Nothing legitimate produces that. A fault.
///
/// Only `}`, `]`, `,` and whitespace count, and the residue must be non-empty. Anything else —
/// a letter, a separator, a fence — means the leftovers are prose or markup rather than a broken
/// envelope, and the reply is left alone.
///
/// Reported, never enforced: the call in front of the brace is complete and correct, and the 84
/// turns it rescued were working turns. Rejecting them would convert 84 recoveries into 84 wasted
/// turns. This only makes the drift countable.
pub fn has_malformed_json_envelope(raw: &str) -> bool {
    let objects = extract_all_json_objects(raw);
    // No object at all is a different failure (`NoJson`), already reported by the error path.
    if objects.is_empty() {
        return false;
    }
    // Only a reply that actually yielded a tool call can be "silently accepted" — a stray brace
    // around an incidental prose dict is not a malformed CALL.
    if !objects.iter().any(|o| o.contains("\"tool\"")) {
        return false;
    }
    // Remove each extracted object from the raw text, in order, leaving only what sat outside
    // them. Slice arithmetic (not `replace`) so an object appearing twice cannot over-delete.
    let mut residue = String::new();
    let mut cursor = 0usize;
    for obj in &objects {
        let start = (obj.as_ptr() as usize) - (raw.as_ptr() as usize);
        residue.push_str(&raw[cursor..start]);
        cursor = start + obj.len();
    }
    residue.push_str(&raw[cursor..]);

    let trimmed = residue.trim();
    !trimmed.is_empty() && trimmed.chars().all(|c| matches!(c, '}' | ']' | ','))
}

/// The fault detail for a reply flagged by [`has_malformed_json_envelope`], naming the stray
/// characters so the count is readable without opening the transcript.
pub fn malformed_envelope_detail(raw: &str) -> String {
    let objects = extract_all_json_objects(raw);
    let mut residue = String::new();
    let mut cursor = 0usize;
    for obj in &objects {
        let start = (obj.as_ptr() as usize) - (raw.as_ptr() as usize);
        residue.push_str(&raw[cursor..start]);
        cursor = start + obj.len();
    }
    residue.push_str(&raw[cursor..]);
    let stray = residue.trim();
    format!(
        "the reply's tool call parsed, but it was wrapped in stray JSON punctuation (`{stray}`) \
         -- the object was accepted by the balanced-brace scan and the extra characters silently \
         discarded. The model's envelope is drifting; this reply was NOT valid JSON."
    )
}

/// The note appended to a recovered call's observation, so the model learns the right NAME
/// rather than silently having its mistake papered over. `named` is what it wrote, `recovered`
/// is what actually ran.
pub fn mislabelled_tool_note(named: &str, recovered: &str) -> String {
    let article = if recovered.starts_with(['a', 'e', 'i', 'o', 'u']) {
        "an"
    } else {
        "a"
    };
    format!("[you named {named}; your arguments were {article} {recovered} call, so it ran as one]")
}

/// The `(named, recovered)` pair when `raw`'s single call was recovered by
/// [`repair_mislabelled_tool_call`], for the loop to render
/// [`mislabelled_tool_note`] onto the turn's observation. `None` when no rung fired.
///
/// Mirrors [`is_truncated_write_salvage`]: the salvage runs inside `extract`, and the loop asks
/// this afterwards to find out whether it did, because a [`ValidatedCall`] carries no room for a
/// harness note.
pub fn mislabelled_tool_recovery(raw: &str, registry: &ToolRegistry) -> Option<(String, String)> {
    let (valid, _) = validated_calls(raw, registry);
    if !valid.is_empty() {
        return None; // the strict path succeeded — this rung never ran
    }
    for json in extract_all_json_objects(raw) {
        if !json.contains("\"tool\"") {
            continue;
        }
        let Ok(value) = serde_json::from_str::<serde_json::Value>(json)
            .or_else(|_| serde_json::from_str(&escape_raw_control_chars_in_strings(json)))
        else {
            continue;
        };
        // `continue`, not `?`: a later object in the reply may still be the recovered call.
        let Some(named) = value
            .get("tool")
            .and_then(|v| v.as_str())
            .map(str::to_string)
        else {
            continue;
        };
        if let Some(fixed) = repair_mislabelled_tool_call(&value, registry) {
            if let Ok(call) = registry.validate(&fixed) {
                return Some((named, call.name));
            }
        }
    }
    None
}
