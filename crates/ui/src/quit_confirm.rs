//! Asking before quitting while agents work or terminals run something.
//!
//! Neovim's own `confirm qa` knows its buffers, not the GUI's agents and terminals; quitting ends
//! them. `warning` decides whether to ask and what to say; the dialog is `VimApp::show_quit_confirm`.

use crate::agent_status::AgentState;

/// What would end with a window: each agent (its tab's name and state) and the program each
/// terminal runs besides its shell.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Busy {
    pub agents: Vec<(String, AgentState)>,
    pub terminals: Vec<Program>,
    /// What git is doing ("Pushing"), with the folder of its window if that is another one.
    pub git: Vec<String>,
}

/// A program a terminal runs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Program {
    /// Empty: not known.
    pub name: String,
    /// The folder of its window, if that is another one.
    pub folder: Option<String>,
}

/// The question to ask before quitting, or `None` when nothing counts. `agent` and `terminal` are
/// `[agent] confirm_quit` and `[terminal] confirm_quit`; `verb`: "Quit" or "Close". (An empty name:
/// a program that isn't known.)
pub fn warning(busy: &Busy, agent: bool, terminal: bool, verb: &str) -> Option<String> {
    what_ends(busy, agent, terminal).map(|what| format!("{what}. {verb} anyway?"))
}

/// What counts of what would end, in words.
pub fn what_ends(busy: &Busy, agent: bool, terminal: bool) -> Option<String> {
    let agents: Vec<&(String, AgentState)> = busy.agents.iter().filter(|(_, s)| *s != AgentState::Idle).collect();
    let agents = if agent { &agents[..] } else { &[] };
    let terminals = if terminal { &busy.terminals[..] } else { &[] };
    let mut parts = Vec::new();
    match agents {
        [] => {}
        [(name, AgentState::Waiting)] => parts.push(format!("{name} is waiting for you")),
        [(name, _)] => parts.push(format!("{name} is still working")),
        many => parts.push(format!("{} agents are still working", many.len())),
    }
    let program = |p: &Program| {
        let name = if p.name.is_empty() { "a program".to_owned() } else { format!("`{}`", p.name) };
        p.folder.as_ref().map_or(name.clone(), |f| format!("{name} in {f}"))
    };
    match terminals {
        [] => {}
        [one] => parts.push(format!("1 terminal is running {}", program(one))),
        many => {
            let names: Vec<String> = many.iter().map(program).collect();
            let (last, rest) = names.split_last().unwrap();
            parts.push(format!("{} terminals are running {} and {last}", many.len(), rest.join(", ")));
        }
    }
    if !busy.git.is_empty() {
        parts.push(format!("git isn't done yet ({})", busy.git.join(", ")));
    }
    (!parts.is_empty()).then(|| parts.join(" and "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(name: &str, state: AgentState) -> (String, AgentState) {
        (name.to_owned(), state)
    }

    fn ask(agents: &[(String, AgentState)], terminals: &[&str], a: bool, t: bool) -> Option<String> {
        let terminals: Vec<Program> = terminals.iter().map(|s| Program { name: s.to_string(), folder: None }).collect();
        warning(&Busy { agents: agents.to_vec(), terminals, git: vec![] }, a, t, "Quit")
    }

    #[test]
    fn nothing_busy_asks_nothing() {
        assert_eq!(ask(&[], &[], true, true), None);
        // Idle agents don't count.
        assert_eq!(ask(&[agent("Claude", AgentState::Idle)], &[], true, true), None);
    }

    #[test]
    fn one_agent_is_named() {
        assert_eq!(ask(&[agent("Claude", AgentState::Running)], &[], true, false).unwrap(), "Claude is still working. Quit anyway?");
        assert_eq!(ask(&[agent("Fix the bug", AgentState::Waiting)], &[], true, false).unwrap(), "Fix the bug is waiting for you. Quit anyway?");
    }

    #[test]
    fn several_agents_are_counted() {
        let two = [agent("Claude", AgentState::Running), agent("Codex", AgentState::Waiting)];
        assert_eq!(ask(&two, &[], true, false).unwrap(), "2 agents are still working. Quit anyway?");
        // An idle one among them isn't counted.
        let one_idle = [agent("Claude", AgentState::Running), agent("Codex", AgentState::Idle)];
        assert_eq!(ask(&one_idle, &[], true, false).unwrap(), "Claude is still working. Quit anyway?");
    }

    #[test]
    fn terminals_count_only_when_asked() {
        let two = [agent("Claude", AgentState::Running), agent("Codex", AgentState::Running)];
        assert_eq!(ask(&two, &["cargo test"], true, false).unwrap(), "2 agents are still working. Quit anyway?");
        assert_eq!(ask(&two, &["cargo test"], true, true).unwrap(), "2 agents are still working and 1 terminal is running `cargo test`. Quit anyway?");
        assert_eq!(ask(&[], &["cargo"], false, true).unwrap(), "1 terminal is running `cargo`. Quit anyway?");
        assert_eq!(ask(&[], &["cargo", "npm", ""], false, true).unwrap(), "3 terminals are running `cargo`, `npm` and a program. Quit anyway?");
        assert_eq!(ask(&[], &["cargo"], true, false), None);
    }

    #[test]
    fn a_terminal_in_another_window_is_named_with_its_folder() {
        let terminals = vec![
            Program { name: "npm".into(), folder: None },
            Program { name: "make".into(), folder: Some("two".into()) },
        ];
        let busy = Busy { terminals, ..Busy::default() };
        assert_eq!(warning(&busy, true, true, "Quit").unwrap(), "2 terminals are running `npm` and `make` in two. Quit anyway?");
    }

    #[test]
    fn what_git_does_is_asked_about() {
        let busy = Busy { git: vec!["Pushing".into(), "Committing in two".into()], ..Busy::default() };
        assert_eq!(warning(&busy, false, false, "Quit").unwrap(), "git isn't done yet (Pushing, Committing in two). Quit anyway?");
    }

    #[test]
    fn agents_off_leaves_them_out() {
        let one = [agent("Claude", AgentState::Running)];
        assert_eq!(ask(&one, &[], false, false), None);
        assert_eq!(ask(&one, &["vim"], false, true).unwrap(), "1 terminal is running `vim`. Quit anyway?");
    }
}
