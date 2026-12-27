//! What the New session dialog asks git and GitHub, off the UI thread: the default branch fetched as
//! it opens, the branches there are, and the pull requests that its words find.

use std::time::Duration;

use gpui::{Context, prelude::*};
use glasscode_core::git;
use glasscode_core::github::{self, PrHit};

use crate::new_session::{Tried, problem};
use crate::theme;
use crate::workspace::Workspace;

/// "2 hours ago", for that many seconds.
pub fn ago_secs(secs: i64) -> String {
    let minutes = secs.max(0) / 60;
    match minutes {
        0..=1 => "just now".into(),
        2..=59 => format!("{minutes} min ago"),
        60..=119 => "1 hour ago".into(),
        120..=1439 => format!("{} hours ago", minutes / 60),
        1440..=2879 => "yesterday".into(),
        _ => format!("{} days ago", minutes / 1440),
    }
}

/// Where a PR stands, in a word or two, and its color.
pub fn pr_state(hit: &PrHit) -> (&'static str, gpui::Hsla) {
    match (hit.state.as_str(), hit.draft, hit.review_decision.as_str()) {
        ("MERGED", _, _) => ("Merged", theme::codex()),
        ("CLOSED", _, _) => ("Closed", theme::muted()),
        (_, true, _) => ("Draft", theme::muted()),
        (_, _, "APPROVED") => ("Approved", theme::added()),
        (_, _, "CHANGES_REQUESTED") => ("Changes requested", theme::removed()),
        _ => ("Waiting for review", theme::modified()),
    }
}

impl Workspace {
    /// The dialog's project folder on this computer, or its repository on the server.
    fn new_session_target(&self) -> Option<(Option<std::path::PathBuf>, Option<String>)> {
        let form = self.new_session()?;
        if form.on_server {
            let repo = self.server.state.as_ref().and_then(|s| s.repos.get(&form.project_id).cloned());
            Some((None, repo))
        } else {
            Some((self.state.project(&form.project_id).map(|p| p.root.clone()), None))
        }
    }

    /// The folder of the dialog's project, when it is on this computer and has git.
    fn new_session_root(&self) -> Option<std::path::PathBuf> {
        let form = self.new_session().filter(|form| !form.on_server && !form.plain)?;
        self.state.project(&form.project_id).map(|p| p.root.clone())
    }

    /// Fetch the default branch as the dialog opens (this computer), so it can say where a new
    /// branch starts. The server fetches when it creates the worktree.
    pub fn new_session_fetch_base(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.new_session_root() else { return };
        if self.new_session().is_some_and(|form| form.fresh_for.as_ref() == Some(&root)) {
            return;
        }
        let wanted = root.clone();
        self.with_new_session(|form| {
            form.fresh = None;
            form.fresh_for = Some(root.clone());
        });
        let fetch = !self.state.prefs.fresh_main_off;
        let task = cx.background_spawn(async move { git::start_base(&root, fetch) });
        cx.spawn(async move |this, cx| {
            let fresh = task.await;
            let _ = this.update(cx, |this, cx| {
                this.with_new_session(|form| {
                    if form.fresh_for.as_ref() == Some(&wanted) {
                        form.fresh = Some(fresh);
                    }
                });
                cx.notify();
            });
        })
        .detach();
    }

    /// List the project's branches, once for each project. A list from before stays until the new
    /// one is there.
    pub fn new_session_list_branches(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.new_session_root() else { return };
        if self.new_session().is_some_and(|form| form.branches_for.as_ref() == Some(&root)) {
            return;
        }
        let wanted = root.clone();
        self.with_new_session(|form| form.branches_for = Some(root.clone()));
        let task = cx.background_spawn(async move { git::branches(&root).map_err(|err| format!("{err:#}")) });
        cx.spawn(async move |this, cx| {
            let branches = task.await;
            let _ = this.update(cx, |this, cx| {
                this.with_new_session(|form| {
                    if form.branches_for.as_ref() == Some(&wanted) {
                        form.branches = Some(branches);
                    }
                });
                cx.notify();
            });
        })
        .detach();
    }

    /// Search once typing settles.
    pub fn pr_search_soon(&mut self, cx: &mut Context<Self>) {
        let Some(typed) = self.new_session().map(|form| form.pr_query.read(cx).text()) else { return };
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(350)).await;
            let _ = this.update(cx, |this, cx| {
                if this.new_session().is_some_and(|form| form.pr_query.read(cx).text() == typed) {
                    this.pr_search_now(cx);
                }
            });
        })
        .detach();
    }

    /// Search for what is typed. Nothing typed: the newest open ones, and those that ask for the
    /// person's review.
    pub fn pr_search_now(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.new_session().filter(|form| !form.project_id.is_empty() && form.pr_elsewhere.is_none()) else { return };
        let query = form.pr_query.read(cx).text().trim().to_string();
        let key = format!("{}|{}|{query}", form.on_server, form.project_id);
        if form.pr_searched.as_deref() == Some(key.as_str()) {
            return;
        }
        let Some((root, repo)) = self.new_session_target() else { return };
        let env = self.env.clone();
        self.with_new_session(|form| {
            form.pr_searched = Some(key.clone());
            form.pr_hits = None;
            form.pr_asked = Vec::new();
            form.pr_problem = None;
        });
        cx.notify();
        let task = cx.background_spawn(async move {
            let repo = repo
                .or_else(|| root.as_deref().and_then(github::repo_slug))
                .ok_or_else(|| anyhow::anyhow!("This project has no GitHub repository (origin is not on GitHub)."))?;
            let hits = github::search_prs(&repo, &query, &env)?;
            // Those come on top, and are no reason to show nothing when they cannot be had.
            let asked = if query.is_empty() { github::review_requests(&repo, &env).unwrap_or_default() } else { Vec::new() };
            Ok::<_, anyhow::Error>((hits, asked))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let mut named = None;
                this.with_new_session(|form| {
                    if form.pr_searched.as_deref() != Some(key.as_str()) {
                        return;
                    }
                    match result {
                        Ok((hits, asked)) => {
                            // A link named one: that is the pick.
                            named = form.pr_wanted.take().and_then(|number| hits.iter().find(|hit| hit.number == number).cloned());
                            form.pr_hits = Some(hits);
                            form.pr_asked = asked;
                        }
                        Err(err) => form.pr_problem = Some(problem(Tried::Search, &format!("{err:#}"))),
                    }
                });
                if let Some(hit) = named {
                    this.new_session_pick(hit, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
}
