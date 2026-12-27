//! The question an agent's terminal is showing right now — Claude's "Do you want to
//! proceed?", Codex's "Would you like to run the following command?" — read from the screen
//! so a phone can show it as buttons and answer it with the same keys a person would press.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PendingPrompt {
    /// The box's heading ("Bash command", "Edit file"), when it has one.
    #[serde(default)]
    pub title: Option<String>,
    /// "Do you want to proceed?"
    pub question: String,
    /// What it is about, as shown: the command, the file, its description.
    #[serde(default)]
    pub detail: Vec<String>,
    pub options: Vec<PromptOption>,
    /// The highlighted option (0-based); answering moves from here with the arrow keys.
    pub selected: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PromptOption {
    pub number: u32,
    pub label: String,
    /// Choosing it means "no, do this instead": the answer carries text for the agent.
    #[serde(default)]
    pub wants_text: bool,
}

/// Box drawing and the frame characters agents put around a question.
fn strip_frame(line: &str) -> &str {
    let frame = |c: char| matches!(c, '│' | '┃' | '║' | '╭' | '╮' | '╰' | '╯' | '─' | '━' | '┌' | '┐' | '└' | '┘' | '▌' | '▐') || c.is_whitespace();
    line.trim_matches(frame)
}

fn is_rule(line: &str) -> bool {
    // A horizontal line (a box edge or a separator), not an empty row inside a box.
    let t = line.trim();
    let horizontal = |c: char| matches!(c, '─' | '━' | '═' | '-' | '╌' | '┄');
    t.chars().filter(|&c| horizontal(c)).count() >= 3 && t.chars().all(|c| horizontal(c) || matches!(c, '│' | '╭' | '╮' | '╰' | '╯' | '┌' | '┐' | '└' | '┘' | ' '))
}

/// `❯ 1. Yes` / `  2. Yes, and don't ask again` / `› 1. Yes, proceed (y)`:
/// (highlighted, number, label).
fn option_line(line: &str) -> Option<(bool, u32, String)> {
    let t = strip_frame(line);
    let (marked, rest) = match t.chars().next()? {
        '❯' | '›' | '▶' | '>' | '→' => (true, t[t.chars().next()?.len_utf8()..].trim_start()),
        _ => (false, t),
    };
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() || digits.len() > 2 {
        return None;
    }
    let after = &rest[digits.len()..];
    let label = after.strip_prefix('.').or_else(|| after.strip_prefix(')'))?;
    if !label.starts_with(' ') {
        return None;
    }
    let label = label.trim();
    if label.is_empty() {
        return None;
    }
    Some((marked, digits.parse().ok()?, label.to_string()))
}

fn wants_text(label: &str) -> bool {
    let l = label.to_lowercase();
    l.contains("what to do differently") || l.contains("tell claude") || l.contains("tell codex") || l.contains("provide feedback") || l.contains("give feedback")
}

/// Footer lines agents print under a question ("Esc to cancel · Tab to amend").
fn is_footer(line: &str) -> bool {
    let l = line.to_lowercase();
    l.contains("esc to") || l.contains("to cancel") || l.contains("tab to") || l.contains("enter to") || l.contains("press enter") || l.contains("ctrl+") || l.contains("shift+tab") || l.starts_with('⏵')
}

/// The open question at the bottom of the screen, if there is one.
///
/// Only a numbered list with exactly one highlighted entry counts (that is a menu waiting for a
/// key); a numbered list in the agent's own reply has no highlight and is left alone.
pub fn parse(screen: &str) -> Option<PendingPrompt> {
    parse_numbered(screen).or_else(|| parse_unnumbered(screen))
}

/// A selector whose options carry no numbers, answered with the arrows and Enter: Claude 2.1's
/// "trust this folder?" (`❯ No, exit` over `  Yes, I trust this folder`, chosen "No, exit"). Only
/// over the footer "Enter to confirm", so the agent's input box (`❯ Try …`) and its slash-command
/// list never read as a question. Its options are numbered in screen order.
fn parse_unnumbered(screen: &str) -> Option<PendingPrompt> {
    let lines: Vec<&str> = screen.lines().collect();
    let marked_label = |line: &str| -> Option<String> {
        let t = strip_frame(line);
        let first = t.chars().next()?;
        matches!(first, '❯' | '›' | '▶' | '→').then(|| t[first.len_utf8()..].trim().to_string()).filter(|l| !l.is_empty())
    };
    let item = |line: &str| -> bool {
        let t = strip_frame(line);
        !t.is_empty() && !is_rule(line) && !is_footer(t) && !t.ends_with('?') && !t.ends_with(':') && t.split_whitespace().count() <= 8 && option_line(line).is_none()
    };
    // The footer that confirms with Enter, near the bottom, and the options right above it.
    let footer = lines.iter().rposition(|l| strip_frame(l).to_lowercase().contains("enter to confirm"))?;
    if lines[footer + 1..].iter().filter(|l| !strip_frame(l).trim().is_empty()).count() > 3 {
        return None;
    }
    let mut last = footer;
    while last > 0 && strip_frame(lines[last - 1]).is_empty() {
        last -= 1;
    }
    let last = last.checked_sub(1)?;
    let mut first = last;
    while first > 0 && (item(lines[first - 1]) || marked_label(lines[first - 1]).is_some()) && last - first < 6 {
        first -= 1;
    }
    let mut options = Vec::new();
    let mut selected = None;
    for line in &lines[first..=last] {
        let (marked, label) = match marked_label(line) {
            Some(label) => (true, label),
            None if item(line) => (false, strip_frame(line).to_string()),
            None => return None,
        };
        if marked {
            if selected.is_some() {
                return None;
            }
            selected = Some(options.len());
        }
        options.push(PromptOption { number: options.len() as u32 + 1, label, wants_text: false });
    }
    let selected = selected?;
    if options.len() < 2 {
        return None;
    }
    // The question: the nearest line above that asks one (it may go on past its '?'), else the
    // nearest real line.
    let above = first.saturating_sub(14)..first;
    let q = above.clone().rev().find(|&i| strip_frame(lines[i]).contains('?')).or_else(|| above.rev().find(|&i| !strip_frame(lines[i]).is_empty() && !is_rule(lines[i])))?;
    let question = strip_frame(lines[q]).to_string();
    let detail: Vec<String> = lines[q + 1..first].iter().map(|l| strip_frame(l).to_string()).filter(|l| !l.is_empty() && !is_rule(l)).take(8).collect();
    Some(PendingPrompt { title: None, question, detail, options, selected })
}

fn parse_numbered(screen: &str) -> Option<PendingPrompt> {
    let lines: Vec<&str> = screen.lines().collect();
    // The last option line, near the bottom (only footers may follow it).
    let last = lines.iter().rposition(|l| option_line(l).is_some())?;
    // An open menu is the last thing on the screen: only its footer ("Esc to cancel") may follow.
    // Anything else below it (the agent's next reply, an input box) means it was answered.
    let after: Vec<&str> = lines[last + 1..].iter().map(|l| strip_frame(l)).filter(|l| !l.is_empty()).collect();
    if after.len() > 3 || after.iter().any(|l| !is_footer(l)) {
        return None;
    }
    // Walk up to the first option, folding wrapped label lines into the option above them.
    let mut first = last;
    let mut i = last;
    while i > 0 {
        i -= 1;
        let t = strip_frame(lines[i]);
        if option_line(lines[i]).is_some() {
            first = i;
            continue;
        }
        if t.is_empty() || is_rule(lines[i]) || t.ends_with('?') || i + 6 < first {
            break;
        }
        // An indented continuation line of the option above (wrapped label): keep going.
        if lines[i].starts_with("  ") || lines[i].starts_with("│ ") {
            continue;
        }
        break;
    }
    let mut options: Vec<PromptOption> = Vec::new();
    let mut selected = None;
    for line in &lines[first..=last] {
        match option_line(line) {
            Some((marked, number, label)) => {
                if marked {
                    if selected.is_some() {
                        return None;
                    }
                    selected = Some(options.len());
                }
                options.push(PromptOption { number, wants_text: false, label });
            }
            None => {
                let t = strip_frame(line);
                if let (Some(option), false) = (options.last_mut(), t.is_empty()) {
                    option.label.push(' ');
                    option.label.push_str(t);
                }
            }
        }
    }
    let selected = selected?;
    if options.len() < 2 || options.iter().enumerate().any(|(i, o)| o.number as usize != i + 1) {
        return None;
    }
    for option in &mut options {
        option.wants_text = wants_text(&option.label);
    }
    // The question: the nearest line above the options ending in '?'. Trust-this-folder,
    // onboarding and theme selectors phrase their headline as a statement, not a question,
    // so when there is no '?' line we fall back to the nearest real line above the options.
    // A numbered reply can't reach here: it has no highlighted option (selected is None above).
    let q = match (first.saturating_sub(14)..first).rev().find(|&i| strip_frame(lines[i]).ends_with('?')) {
        Some(q) => q,
        None => (first.saturating_sub(14)..first).rev().find(|&i| {
            let t = strip_frame(lines[i]);
            !t.is_empty() && !is_rule(lines[i]) && !is_footer(t) && option_line(lines[i]).is_none()
        })?,
    };
    let question = strip_frame(lines[q]).to_string();
    // The box: from its top edge down to the question; without a box, from the blank line above.
    let near = q.saturating_sub(12)..q;
    let edge = near.clone().rev().find(|&i| lines[i].trim_start().starts_with('╭') || lines[i].trim_start().starts_with('┌') || is_rule(lines[i]));
    let blank = near.rev().find(|&i| strip_frame(lines[i]).is_empty());
    let top = edge.or(blank).map(|i| i + 1).unwrap_or(q.saturating_sub(8));
    let body: Vec<String> = lines[top.max(q.saturating_sub(10))..q].iter().map(|l| strip_frame(l).to_string()).filter(|l| !l.is_empty() && !is_rule(l)).collect();
    // A short first line over more detail is the box's heading ("Bash command").
    let (title, detail) = match body.split_first() {
        Some((head, rest)) if !rest.is_empty() && head.split_whitespace().count() <= 4 && !head.starts_with('$') => (Some(head.clone()), rest.to_vec()),
        _ => (None, body),
    };
    Some(PendingPrompt { title, question, detail: detail.into_iter().take(8).collect(), options, selected })
}

/// A selection menu is on screen right now (a highlighted `❯`/`›` option near the bottom),
/// even if `parse` could not turn it into buttons. A numbered reply never has a highlight,
/// so this stays false for the agent's own lists — it means "the agent is waiting on a key".
pub fn has_live_menu(screen: &str) -> bool {
    screen.lines().rev().take(40).any(|l| matches!(option_line(l), Some((true, _, _))))
}

/// A question is at the bottom of the screen that [`parse`] cannot read: a live menu it could not
/// turn into options (`has_live_menu`), or a yes/no question (`(y/n)`, `[Y/n]`), where Enter takes
/// the default.
pub fn unreadable_question(screen: &str) -> bool {
    if parse(screen).is_some() {
        return false;
    }
    let yes_no = screen.lines().rev().map(strip_frame).filter(|l| !l.trim().is_empty()).take(4).any(|line| {
        let l = line.to_lowercase().replace(' ', "");
        ["(y/n)", "[y/n]", "(yes/no)", "[yes/no]"].iter().any(|form| l.contains(form))
    });
    yes_no || has_live_menu(screen)
}

/// Codex waits for a key on a question of its own: one [`parse`] reads, or a menu over the line of
/// keys that Codex 0.172 ends its questions with ("enter continue · esc back"), which `parse` does
/// not know. A message that starts with "1." stands under the same `›`, but never over that line.
pub fn codex_asks(screen: &str) -> bool {
    let keys = |line: &str| line.starts_with("enter ") && line.contains(" · esc ");
    let mut below = screen.lines().rev().map(strip_frame).filter(|line| !line.is_empty());
    parse(screen).is_some() || (below.next().is_some_and(keys) && below.take(12).any(|line| matches!(option_line(line), Some((true, _, _)))))
}

/// Why keys from a caller other than the person may not go into a session showing `screen`
/// (ops-5): on a question there, only Esc goes. One Glasscode reads is answered by its prompt id
/// (`session answer`), so keys alone never pick an option that allows something for good; one it
/// cannot read is the person's to answer, as Enter, an arrow or y/n could choose anything.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeysRefused {
    /// A question Glasscode reads: answer it by its prompt id.
    Readable,
    /// A question Glasscode cannot read: the person answers it.
    Unreadable,
}

/// [`KeysRefused`] for `keys` (the words of `session keys`) on `screen`, or none when they may go.
pub fn keys_refused(screen: &str, keys: &[&str]) -> Option<KeysRefused> {
    if keys.iter().all(|k| matches!(k.to_lowercase().as_str(), "esc" | "escape")) {
        return None;
    }
    if parse(screen).is_some() {
        return Some(KeysRefused::Readable);
    }
    unreadable_question(screen).then_some(KeysRefused::Unreadable)
}

/// The keys that pick `number` from `prompt`: arrows from the highlighted option, then Enter.
pub fn keys_for(prompt: &PendingPrompt, number: u32) -> Option<Vec<&'static str>> {
    let target = prompt.options.iter().position(|o| o.number == number)?;
    let mut keys = Vec::new();
    if target > prompt.selected {
        keys.extend(std::iter::repeat_n("Down", target - prompt.selected));
    } else {
        keys.extend(std::iter::repeat_n("Up", prompt.selected - target));
    }
    keys.push("Enter");
    Some(keys)
}

/// The id of a prompt as a caller decides on it (ops-5): its session, heading, question, what it
/// is about and its options' labels; not which option is highlighted, which the arrow keys move.
/// An answer names it, so that keys never land on another prompt than the one judged.
pub fn prompt_id(session: &str, prompt: &PendingPrompt) -> String {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    for part in [session, prompt.title.as_deref().unwrap_or_default(), &prompt.question] {
        hash.update(part.as_bytes());
        hash.update([0]);
    }
    for line in &prompt.detail {
        hash.update(line.as_bytes());
        hash.update([1]);
    }
    for option in &prompt.options {
        hash.update(option.number.to_string().as_bytes());
        hash.update(option.label.as_bytes());
        hash.update([2]);
    }
    let digest = hash.finalize();
    format!("p-{}", digest.iter().take(6).map(|b| format!("{b:02x}")).collect::<String>())
}

/// Whether choosing `option` grants something for good ("Yes, and don't ask again", "always",
/// "for this session"): the person's alone to choose.
pub fn grants_for_good(option: &PromptOption) -> bool {
    let label = option.label.to_lowercase().replace('’', "'");
    // Trusting a folder lasts too: Claude reads its settings and hooks from then on.
    ["don't ask again", "do not ask again", "always", "this session", "all edits", "allow all", "remember", "trust this folder"].iter().any(|words| label.contains(words))
}

/// Why an answer cannot be sent to the prompt on `screen` now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    /// No prompt, or another one than `prompt_id` names.
    Stale,
    /// No option has that label.
    NoOption(Vec<String>),
}

/// The option of the prompt on `screen` that `label` names, if that prompt is still `prompt_id`:
/// the prompt as it is now, and the option. The label is matched as shown, ignoring case and the
/// spaces around it.
pub fn answer_on(screen: &str, session: &str, id: &str, label: &str) -> Result<(PendingPrompt, PromptOption), Refused> {
    let Some(prompt) = parse(screen).filter(|p| prompt_id(session, p) == id) else { return Err(Refused::Stale) };
    let wanted = label.trim().to_lowercase();
    match prompt.options.iter().find(|o| o.label.trim().to_lowercase() == wanted).cloned() {
        Some(option) => Ok((prompt, option)),
        None => Err(Refused::NoOption(prompt.options.iter().map(|o| o.label.clone()).collect())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ops-5: keys from a caller that is not the person go into a question on screen only as Esc,
    /// whether Glasscode reads the question or not: Enter or an arrow on a menu it cannot read, or
    /// Enter on a `[Y/n]`, could choose anything (allow a command for good). With no question on
    /// screen they go as before.
    #[test]
    fn keys_from_others_never_answer_a_question_glasscode_cannot_read() {
        // A menu `parse` cannot read: its numbers skip one.
        let menu = "Allow the tool?\n❯ 1. Yes, allow it\n  3. Yes, and always allow it\n  4. No\n";
        assert!(parse(menu).is_none() && unreadable_question(menu));
        let yes_no = "Overwrite src/main.rs? [Y/n]\n";
        assert!(unreadable_question(yes_no));
        for screen in [menu, yes_no] {
            for keys in [&["enter"][..], &["down", "enter"], &["up"]] {
                assert_eq!(keys_refused(screen, keys), Some(KeysRefused::Unreadable), "{keys:?} on {screen:?}");
            }
            assert_eq!(keys_refused(screen, &["esc"]), None, "Esc dismisses it");
        }
        // One Glasscode reads is answered by its prompt id.
        assert_eq!(keys_refused(CLAUDE, &["enter"]), Some(KeysRefused::Readable));
        // No question: the keys go.
        let idle = "⏺ Done: the tests pass.\n\n> \n";
        assert!(!unreadable_question(idle));
        assert_eq!(keys_refused(idle, &["enter"]), None);
        // A numbered list in the agent's own reply is no question.
        let reply = "Steps:\n1. Build\n2. Test\n";
        assert_eq!(keys_refused(reply, &["down"]), None);
    }

    /// Codex 0.172 asks before it starts, and its line of keys is not the one `parse` knows.
    #[test]
    fn codex_asks_before_it_starts() {
        let trust = "  Folder access\n  C:\\repos\\tides\n\n  Trust this folder? Codex can read, edit, and run files here,\n  subject to your permission settings.\n\n› 1. Trust and continue\n  2. Back to Agent Command Center\n\n  enter continue · esc back\n\n";
        let hooks = "  Hooks need review\n  16 hooks are new or changed.\n\n  1. Review hooks\n  2. Trust all and continue\n› 3. Continue without trusting (hooks won't run)\n\n  enter confirm · esc skip\n";
        for screen in [trust, hooks] {
            assert!(parse(screen).is_none() && codex_asks(screen), "{screen}");
        }
        // At work, with a message that is a list above its box.
        let works = "› 1. Fix the test\n  2. Run it\n\n• Working (3s · esc to interrupt)\n\n› Ask Codex to do anything\n\n  ← for agents · ? for shortcuts\n";
        let typed = "› 1. Fix the test\n\n  gpt · ~/repos/tides\n  ← for agents · ? for shortcuts\n";
        for screen in [works, typed, ""] {
            assert!(!codex_asks(screen), "{screen}");
        }
    }

    const CLAUDE: &str = "\
⏺ Nested groups now inherit their parent's role.

╭──────────────────────────────────────────────────────────────╮
│ Bash command                                                 │
│                                                              │
│   git push origin feat/group-roles                           │
│   Push the fix to the PR branch                              │
│                                                              │
│ Do you want to proceed?                                      │
│ ❯ 1. Yes                                                     │
│   2. Yes, and don't ask again for git push commands in       │
│   /home/dev/app                                         │
│   3. No, and tell Claude what to do differently (esc)        │
╰──────────────────────────────────────────────────────────────╯
";

    const CODEX: &str = "\
• Ran bun test
  └ 41 pass

  Would you like to run the following command?

  $ git push origin fix/pwa-app-icons

› 1. Yes, proceed (y)
  2. Yes, and don't ask again for this command (a)
  3. No, and tell Codex what to do differently (esc)

  Press enter to confirm or esc to cancel
";

    /// The answer's prompt is the one decided on: another command in the same box, or no box,
    /// is stale; the highlighted row moving is not.
    #[test]
    fn answer_fails_on_changed_prompt() {
        let decided = parse(CLAUDE).unwrap();
        let id = prompt_id("s1", &decided);
        let (_, option) = answer_on(CLAUDE, "s1", &id, " yes ").unwrap();
        assert_eq!(option.number, 1);
        let other = CLAUDE.replace("git push origin feat/group-roles   ", "git push --force origin main   ");
        assert_eq!(answer_on(&other, "s1", &id, "Yes"), Err(Refused::Stale), "another command");
        assert_eq!(answer_on("$ ", "s1", &id, "Yes"), Err(Refused::Stale), "no prompt any more");
        assert_eq!(answer_on(CLAUDE, "s2", &id, "Yes"), Err(Refused::Stale), "another session's");
        let moved = CLAUDE.replace("│ ❯ 1. Yes ", "│   1. Yes ").replace("│   3. No,", "│ ❯ 3. No,");
        assert_eq!(prompt_id("s1", &parse(&moved).unwrap()), id, "the highlight moved: the same prompt");
        assert!(matches!(answer_on(CLAUDE, "s1", &id, "Maybe"), Err(Refused::NoOption(labels)) if labels.len() == 3));
    }

    /// "Don't ask again" is a grant for good: the person's alone.
    #[test]
    fn persistent_option_person_only() {
        for screen in [CLAUDE, CODEX] {
            let prompt = parse(screen).unwrap();
            let good: Vec<bool> = prompt.options.iter().map(grants_for_good).collect();
            assert_eq!(good, [false, true, false], "{:?}", prompt.options);
        }
    }

    #[test]
    fn reads_claudes_permission_box() {
        let p = parse(CLAUDE).expect("prompt");
        assert_eq!(p.title.as_deref(), Some("Bash command"));
        assert_eq!(p.question, "Do you want to proceed?");
        assert_eq!(p.detail, vec!["git push origin feat/group-roles", "Push the fix to the PR branch"]);
        assert_eq!(p.options.len(), 3);
        assert_eq!(p.options[1].label, "Yes, and don't ask again for git push commands in /home/dev/app");
        assert!(p.options[2].wants_text && !p.options[0].wants_text);
        assert_eq!(p.selected, 0);
        assert_eq!(keys_for(&p, 3), Some(vec!["Down", "Down", "Enter"]));
        assert_eq!(keys_for(&p, 1), Some(vec!["Enter"]));
    }

    #[test]
    fn reads_codexs_approval() {
        let p = parse(CODEX).expect("prompt");
        assert_eq!(p.question, "Would you like to run the following command?");
        assert_eq!(p.options.iter().map(|o| o.number).collect::<Vec<_>>(), vec![1, 2, 3]);
        assert_eq!(p.options[0].label, "Yes, proceed (y)");
        assert!(p.options[2].wants_text);
    }

    #[test]
    fn an_answered_menu_is_not_open() {
        let answered = format!("{CLAUDE}\n⏺ Pushed feat/group-roles.\n\n> \n");
        assert_eq!(parse(&answered), None);
        let with_status = format!("{CLAUDE}  ⏵⏵ accept edits on (shift+tab to cycle)\n");
        assert!(parse(&with_status).is_some());
    }

    #[test]
    fn leaves_numbered_replies_alone() {
        let reply = "⏺ Two ways to fix it — which do you prefer?\n  1. Inherit the parent's role\n  2. Copy roles at sync time\n\n> \n  ? for shortcuts\n";
        assert_eq!(parse(reply), None);
        assert_eq!(parse("plain shell\n$ ls\n"), None);
    }

    // Codex's first-run folder-trust selector: the headline is a statement, not a "?" question.
    /// Claude 2.1.328's folder trust, as its screen shows it in a new worktree: options without
    /// numbers, "No, exit" chosen.
    const CLAUDE_TRUST: &str = "\
────────────────────────────────────────────────────────────────────────────
 Accessing workspace:

 /Users/dev/.glasscode/worktrees/app/feat-login

 Quick safety check: Is this a project you created or one you trust? (Like your
 own code, a well-known open source project, or work from your team). If not,
 take a moment to review what's in this folder first.

 Claude Code'll be able to read, edit, and execute files here.

 Security guide

 ❯ No, exit
   Yes, I trust this folder

 Enter to confirm · Esc to cancel
";

    /// Claude's input box and its status line: a highlighted line, but no question.
    const CLAUDE_INPUT: &str = "\
────────────────────────────────────────────────────────────────────────────
❯ Try \"refactor main.rs\"
────────────────────────────────────────────────────────────────────────────
  ⏵⏵ auto mode on (shift+tab to cycle) · ← for agents
";

    /// A list with a highlight that is not answered with Enter to confirm (a slash-command list).
    const SLASH_LIST: &str = "\
> /re
  ❯ /review        Review a pull request
    /resume        Resume a conversation
    /release-notes View release notes
";

    #[test]
    fn reads_claudes_folder_trust_without_numbers() {
        let p = parse(CLAUDE_TRUST).expect("the trust dialog is a prompt");
        assert!(p.question.starts_with("Quick safety check: Is this a project you created or one you trust?"), "{}", p.question);
        assert_eq!(p.options.iter().map(|o| (o.number, o.label.as_str())).collect::<Vec<_>>(), [(1, "No, exit"), (2, "Yes, I trust this folder")]);
        assert_eq!(p.selected, 0, "No, exit is chosen");
        assert_eq!(keys_for(&p, 2), Some(vec!["Down", "Enter"]));
        assert!(grants_for_good(&p.options[1]) && !grants_for_good(&p.options[0]), "trusting a folder is the person's to answer");
        assert!(!unreadable_question(CLAUDE_TRUST));
        assert_eq!(parse(CLAUDE_INPUT), None, "the input box is no question");
        assert_eq!(parse(SLASH_LIST), None, "nor a list without Enter to confirm");
    }

    const CODEX_TRUST: &str = "\
> You are running Codex in /Users/dev/app

  Since this folder is version controlled, you may wish to allow
  Codex to work in this folder without asking for approval.

› 1. Yes, allow Codex to work in this folder without asking for approval
  2. No, ask me to approve edits and commands

  Press enter to confirm
";

    // Claude's onboarding theme selector: also no "?" headline.
    const CLAUDE_THEME: &str = "\
 Let's get started.

 Choose the text style that looks best with your terminal:

❯ 1. Dark mode
  2. Light mode
  3. Dark mode (colorblind-friendly)
";

    #[test]
    fn reads_statement_headed_selectors() {
        let trust = parse(CODEX_TRUST).expect("codex trust prompt");
        // No "?" headline: the question is the nearest statement line; the rest is in detail.
        assert_eq!(trust.question, "Codex to work in this folder without asking for approval.");
        assert!(trust.detail.iter().any(|d| d.contains("version controlled")));
        assert_eq!(trust.options.len(), 2);
        assert_eq!(trust.selected, 0);
        assert_eq!(keys_for(&trust, 2), Some(vec!["Down", "Enter"]));

        let theme = parse(CLAUDE_THEME).expect("claude theme prompt");
        assert_eq!(theme.question, "Choose the text style that looks best with your terminal:");
        assert_eq!(theme.options.len(), 3);
        assert_eq!(theme.selected, 0);
    }
}

/// The agent on this screen has lost its login ("Login expired · Please run /login", "Not logged
/// in · Run /login", Codex asking to sign in): it cannot work until someone signs it in again.
pub fn signed_out(screen: &str) -> bool {
    screen.lines().rev().take(80).any(|line| {
        let l = line.to_lowercase();
        l.contains("run /login") || l.contains("login expired") || l.contains("not logged in") || l.contains("oauth token has expired") || l.contains("invalid api key") || l.contains("run `codex login`") || l.contains("please sign in to codex")
    })
}

#[cfg(test)]
mod signed_out_tests {
    #[test]
    fn spots_a_lost_login_only() {
        assert!(super::signed_out("● Login expired · Please run /login\n❯ "));
        assert!(super::signed_out("  Not logged in · Run /login"));
        // The slash menu lists /login; that is not a lost login.
        assert!(!super::signed_out("  /login     Sign in with your Anthropic account\n❯ /lo"));
        assert!(!super::signed_out("All tests pass."));
    }
}
