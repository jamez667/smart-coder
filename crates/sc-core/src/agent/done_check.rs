//! The done-check at `finish`, for a run whose verification cannot vouch for the task.
//!
//! On a project that was green before the run started, a green suite proves the code still
//! builds — nothing about the change. An edit run asked to make a touch *jiggle* renamed a
//! region string, saw the build pass and called `finish`; the harness reported it done
//! (memosy.ai-vr, 2026-11-29). So when verify can't tell done from not done, `finish` asks
//! a judge one question in a fresh context: does this change do what was asked?
//!
//! The judge only ever *refuses a finish*; it writes nothing. A judge that errors, or says
//! anything but NOT DONE, lets the finish through — and after [`DONE_CHECK_LIMIT`]
//! refusals the finish is honoured regardless, so a judge that always says no cannot hold
//! a run hostage.

use sc_model::{GenerateRequest, Message, ModelBackend};
use sc_tools::Journal;

/// Refusals per run before `finish` is honoured anyway.
pub(super) const DONE_CHECK_LIMIT: usize = 2;

/// Context lines kept around each file's changed span.
const CONTEXT: usize = 2;
/// Lines of diff shown per file, and in total — the judge needs the shape, not every line.
const PER_FILE: usize = 120;
const TOTAL: usize = 400;
/// Lines of whole changed files shown after the diff, in total.
const FILES_TOTAL: usize = 600;

/// What the judge concluded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Verdict {
    Done,
    /// Not done, and what is missing.
    NotDone(String),
}

/// Each changed path once, as (path, first `before`, last `after`); a file edited back to
/// how it started is no change and is left out.
fn net(journal: &Journal) -> Vec<(&str, Option<&str>, Option<&str>)> {
    let mut net: Vec<(&str, Option<&str>, Option<&str>)> = Vec::new();
    for r in journal.records() {
        match net.iter().position(|n| n.0 == r.path) {
            Some(i) => net[i].2 = r.after.as_deref(),
            None => net.push((&r.path, r.before.as_deref(), r.after.as_deref())),
        }
    }
    net.retain(|n| n.1 != n.2);
    net
}

/// Each changed file as it is now, numbered, capped at [`FILES_TOTAL`] lines in all. A diff
/// alone fooled the judge: it showed a `push` of a new "chest" region under a "Jiggle"
/// comment, and the judge took the comment at its word. Seen whole, the same file showed the
/// region only feeds a lookup that already existed — nothing moved.
pub(super) fn changed_files(journal: &Journal) -> String {
    let mut out = String::new();
    let mut budget = FILES_TOTAL;
    for (path, _, after) in net(journal) {
        let Some(after) = after else { continue };
        if budget == 0 {
            out.push_str(&format!("=== {path} (not shown — out of room)\n"));
            continue;
        }
        out.push_str(&format!("=== {path}\n"));
        let lines: Vec<&str> = after.lines().collect();
        let take = lines.len().min(budget);
        for (i, l) in lines[..take].iter().enumerate() {
            out.push_str(&format!("{:>4}  {l}\n", i + 1));
        }
        if take < lines.len() {
            out.push_str(&format!("… {} more line(s)\n", lines.len() - take));
        }
        budget -= take;
    }
    out
}

/// The run's net change, file by file: each path's first `before` against its last `after`,
/// as one `-`/`+` span between the first and last differing line.
pub(super) fn net_changes(journal: &Journal) -> String {
    let mut out = String::new();
    let mut budget = TOTAL;
    for (path, before, after) in net(journal) {
        let head = match (before, after) {
            (None, _) => format!("=== {path} (new file)\n"),
            (_, None) => format!("=== {path} (deleted)\n"),
            _ => format!("=== {path}\n"),
        };
        out.push_str(&head);
        let lines = span(before.unwrap_or(""), after.unwrap_or(""));
        let take = lines.len().min(PER_FILE).min(budget);
        for l in &lines[..take] {
            out.push_str(l);
            out.push('\n');
        }
        if take < lines.len() {
            out.push_str(&format!("… {} more line(s)\n", lines.len() - take));
        }
        budget -= take;
        if budget == 0 {
            break;
        }
    }
    out
}

/// The differing span of `a` → `b` with [`CONTEXT`] lines either side.
fn span(a: &str, b: &str) -> Vec<String> {
    let a: Vec<&str> = a.lines().collect();
    let b: Vec<&str> = b.lines().collect();
    let pre = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let max_suf = a.len().min(b.len()) - pre;
    let suf = a
        .iter()
        .rev()
        .zip(b.iter().rev())
        .take(max_suf)
        .take_while(|(x, y)| x == y)
        .count();
    let start = pre.saturating_sub(CONTEXT);
    let mut out: Vec<String> = a[start..pre].iter().map(|l| format!("  {l}")).collect();
    out.extend(a[pre..a.len() - suf].iter().map(|l| format!("- {l}")));
    out.extend(b[pre..b.len() - suf].iter().map(|l| format!("+ {l}")));
    let tail = b.len() - suf;
    out.extend(
        b[tail..(tail + CONTEXT).min(b.len())]
            .iter()
            .map(|l| format!("  {l}")),
    );
    out
}

/// Read the judge's reply. Only an explicit NOT DONE refuses; anything else — DONE, waffle,
/// an empty reply — lets the finish through. A judge must earn a refusal, never a pass.
///
/// Except one shape: a last line of DONE followed by a reason. Only NOT DONE carries a reason
/// in the format, and measured, Gemma reasoned "chest is not pushable, so the capsules will not
/// jiggle" and then wrote `DONE: the "chest" region is not included…` — its reason, under the
/// wrong word.
pub(super) fn parse_verdict(reply: &str) -> Verdict {
    let upper = reply.to_ascii_uppercase();
    let Some(at) = upper.rfind("NOT DONE") else {
        let last = reply
            .lines()
            .rev()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("");
        let last = last.trim_start_matches(['*', '`', '#', ' ']);
        if last
            .get(..4)
            .is_some_and(|w| w.eq_ignore_ascii_case("DONE"))
        {
            let why = last[4..]
                .trim_start_matches(['*', '`'])
                .trim_start_matches([':', '-', '—', ',', ' '])
                .trim()
                .trim_matches(['<', '>', '*', '`', '.'])
                .trim();
            if !why.is_empty() {
                return Verdict::NotDone(why.to_string());
            }
        }
        return Verdict::Done;
    };
    // The reason is the rest of that line. A judge that echoes the format back
    // ("DONE, or NOT DONE: <reason>") wraps it in the template's brackets; strip them.
    let rest = &reply[at + "NOT DONE".len()..];
    let why = rest
        .lines()
        .next()
        .unwrap_or("")
        .trim_start_matches([':', '-', '—', ' ', '.', '*'])
        .trim()
        .trim_matches(['<', '>', '*', '`'])
        .trim();
    let why = if why.is_empty() {
        "the judge said it is not done, without saying why"
    } else {
        why
    };
    Verdict::NotDone(why.to_string())
}

/// Why `finish` should be refused (`Err`): nothing changed at all, or the judge said NOT DONE.
/// `Ok` lets the finish through and says why, so a pass is as visible in the feed as a refusal
/// -- a judge that passed a fake jiggle left no trace at all, and neither would a broken one.
pub(super) fn refusal(
    judge_backend: &dyn ModelBackend,
    task: &str,
    journal: &Journal,
) -> Result<String, String> {
    let changes = net_changes(journal);
    if changes.is_empty() {
        return Err("you have not changed anything yet.".to_string());
    }
    match judge(judge_backend, task, &changes, &changed_files(journal)) {
        Some(Verdict::Done) => Ok("the judge says the change does the task".to_string()),
        Some(Verdict::NotDone(why)) => Err(why),
        None => Ok(
            "the judge gave no verdict (an error or an empty reply), so the finish is let through"
                .to_string(),
        ),
    }
}

/// Ask `judge`, in a fresh context, whether `changes` accomplish `task`. `files` is each
/// changed file whole, so the judge can follow what the change calls. `None` when the judge
/// errored or said nothing — the caller lets the finish through.
pub(super) fn judge(
    judge: &dyn ModelBackend,
    task: &str,
    changes: &str,
    files: &str,
) -> Option<Verdict> {
    let system = "You check whether a code change does what was asked. You see the task, the \
        change, and each changed file in full as it is now. Building and passing tests is \
        already confirmed — that is NOT the question. The question is whether the program now \
        BEHAVES as the task asks, as someone using it would see. Judge what the code DOES — \
        follow what the changed code calls and where its results go — not what comments, names \
        or summaries claim. Renaming, comments, or groundwork that does not produce the \
        asked-for behaviour is NOT DONE. Your last line must be either the word DONE alone, or \
        NOT DONE: followed by one sentence saying what is still missing."
        .to_string();
    let user = format!(
        "Task:\n{task}\n\nThe change:\n{changes}\nThe changed files as they are now:\n{files}\n\
         Verdict:"
    );
    let mut req = GenerateRequest::new(vec![Message::system(system), Message::user(user)]);
    // Room to reason first, as with the advisor: a thinking model spends tokens before it
    // answers, and a starved budget comes back empty.
    req.max_tokens = 2000;
    req.temperature = 0.0;
    let reply = judge.generate(&req).ok()?;
    let text = reply.content.trim();
    (!text.is_empty()).then(|| parse_verdict(text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sc_tools::EditRecord;

    fn journal(records: Vec<(&str, Option<&str>, Option<&str>)>) -> Journal {
        Journal::from_records(
            records
                .into_iter()
                .map(|(p, b, a)| EditRecord {
                    path: p.into(),
                    before: b.map(Into::into),
                    after: a.map(Into::into),
                })
                .collect(),
        )
    }

    #[test]
    fn only_an_explicit_not_done_refuses() {
        assert_eq!(parse_verdict("Looks right.\nDONE"), Verdict::Done);
        assert_eq!(parse_verdict("hmm"), Verdict::Done);
        assert_eq!(
            parse_verdict("It only renames a region.\nNOT DONE: nothing moves when touched."),
            Verdict::NotDone("nothing moves when touched.".into())
        );
        assert!(matches!(parse_verdict("not done"), Verdict::NotDone(_)));
    }

    #[test]
    fn a_reason_after_done_is_a_refusal() {
        // Measured, word for word: the reasoning said it would not jiggle, the verdict said DONE.
        assert_eq!(
            parse_verdict("`chest` is not pushable.

DONE: the \"chest\" region is not included in the `pushable` function, so the capsules will not jiggle."),
            Verdict::NotDone("the \"chest\" region is not included in the `pushable` function, so the capsules will not jiggle".into())
        );
        assert_eq!(parse_verdict("**DONE.**"), Verdict::Done);
        assert_eq!(
            parse_verdict(
                "It now springs.
Done"
            ),
            Verdict::Done
        );
        assert_eq!(parse_verdict("— DONE"), Verdict::Done);
    }

    #[test]
    fn a_judge_that_echoes_the_format_still_gives_its_reason() {
        // Measured: Gemma ended its reasoning with the template itself, reason in brackets.
        assert_eq!(
            parse_verdict("press() skips it.\nDONE, or NOT DONE: <nothing moves.>"),
            Verdict::NotDone("nothing moves.".into())
        );
        assert_eq!(
            parse_verdict("**NOT DONE:** the bones are never driven.\n"),
            Verdict::NotDone("the bones are never driven.".into())
        );
    }

    #[test]
    fn the_judge_sees_each_changed_file_whole_as_it_is_now() {
        let j = journal(vec![
            ("a.rs", Some("fn a() {}\n"), Some("fn a() {}\nfn b() {}\n")),
            ("gone.rs", Some("x\n"), None),
            ("same.rs", Some("x\n"), Some("x\n")),
        ]);
        let f = changed_files(&j);
        assert!(
            f.contains("=== a.rs\n   1  fn a() {}\n   2  fn b() {}\n"),
            "{f}"
        );
        assert!(!f.contains("gone.rs") && !f.contains("same.rs"), "{f}");
    }

    #[test]
    fn a_file_edited_twice_shows_once_as_its_net_change() {
        let j = journal(vec![
            (
                "a.rs",
                Some("1\n2\n3\n4\n5\n6\n"),
                Some("1\n2\n3\nX\n5\n6\n"),
            ),
            (
                "a.rs",
                Some("1\n2\n3\nX\n5\n6\n"),
                Some("1\n2\n3\nY\n5\n6\n"),
            ),
        ]);
        let d = net_changes(&j);
        assert_eq!(d.matches("=== a.rs").count(), 1, "{d}");
        assert!(d.contains("- 4\n+ Y\n"), "{d}");
        assert!(
            !d.contains("X"),
            "the intermediate state is not the change: {d}"
        );
        assert!(d.contains("  2\n  3\n") && d.contains("  5\n  6\n"), "{d}");
    }

    #[test]
    fn a_new_file_is_all_additions_and_a_reverted_one_is_nothing() {
        let j = journal(vec![
            ("new.rs", None, Some("fn a() {}\n")),
            ("same.rs", Some("x\n"), Some("y\n")),
            ("same.rs", Some("y\n"), Some("x\n")),
        ]);
        let d = net_changes(&j);
        assert!(d.contains("=== new.rs (new file)\n+ fn a() {}\n"), "{d}");
        assert!(!d.contains("same.rs"), "{d}");
    }
}
