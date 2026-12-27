//! A pull request a film is about gets a worktree of its own at its latest commit, which a review of
//! the same pull request does not move and nothing is pushed from.

use std::path::Path;
use std::process::Command;

use glasscode_core::git;

fn output(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new("git").arg("-C").arg(dir).args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "init.defaultBranch=main", "-c", "commit.gpgsign=false"]).args(args).output().unwrap()
}

fn sh(dir: &Path, args: &[&str]) -> String {
    let out = output(dir, args);
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn commit(dir: &Path, file: &str, text: &str, message: &str) -> String {
    std::fs::write(dir.join(file), text).unwrap();
    sh(dir, &["add", "-A"]);
    sh(dir, &["commit", "-qm", message]);
    sh(dir, &["rev-parse", "HEAD"])
}

#[test]
fn a_films_pull_request_is_checked_out_apart_and_cannot_be_pushed() {
    let home = tempfile::tempdir().unwrap();
    // SAFETY: the only test in this binary.
    unsafe { std::env::set_var("GLASSCODE_HOME", home.path().join("home")) };
    let [origin, author, repo] = ["origin.git", "author", "repo"].map(|name| home.path().join(name));
    std::fs::create_dir_all(&author).unwrap();
    sh(home.path(), &["init", "-q", "--bare", origin.to_str().unwrap()]);
    sh(&author, &["init", "-q", "-b", "main"]);
    sh(&author, &["remote", "add", "origin", origin.to_str().unwrap()]);
    let start = commit(&author, "a.txt", "one\n", "init");
    sh(&author, &["push", "-q", "origin", "main"]);
    sh(home.path(), &["clone", "-q", origin.to_str().unwrap(), repo.to_str().unwrap()]);
    let publish = || sh(&author, &["push", "-q", "-f", "origin", "fix/x", "fix/x:refs/pull/7/head"]);
    sh(&author, &["checkout", "-q", "-b", "fix/x"]);
    let first = commit(&author, "b.txt", "fix\n", "fix");
    publish();

    let film = git::checkout_video(&repo, "repo", 7).unwrap();
    assert_eq!((film.branch.as_str(), git::current_branch(&film.path).as_str()), ("video/7", "video/7"));
    assert_eq!(sh(&film.path, &["rev-parse", "HEAD"]), first);
    assert!(git::fetch_branch(&repo, "main"));
    assert_eq!(git::left_from(&film.path, "main"), Some(start.clone()));
    assert_eq!(git::left_from(&film.path, "no-such-branch"), None);
    assert_eq!(git::pull_request_checkout(&film.path).flatten().unwrap().canonicalize().unwrap(), repo.canonicalize().unwrap());
    assert_eq!(git::pull_request_checkout(&repo), None);

    // A push goes nowhere, and says so.
    commit(&film.path, "mine.txt", "x\n", "not for them");
    let before = sh(&origin, &["for-each-ref"]);
    let push = output(&film.path, &["push"]);
    assert!(!push.status.success() && String::from_utf8_lossy(&push.stderr).contains("video-only-do-not-push"), "{}", String::from_utf8_lossy(&push.stderr));
    assert_eq!(sh(&origin, &["for-each-ref"]), before);
    sh(&film.path, &["reset", "-q", "--hard", &first]);

    // A review of the same pull request has a worktree of its own. It fetches a force-push first, and
    // the film's checkout still follows.
    sh(&author, &["reset", "-q", "--hard", "main"]);
    let second = commit(&author, "b.txt", "fix, rewritten\n", "rewritten");
    publish();
    let review = git::checkout_review(&repo, "repo", 7).unwrap();
    assert_ne!(review.path, film.path);
    assert_eq!(sh(&film.path, &["rev-parse", "HEAD"]), first);
    let again = git::checkout_video(&repo, "repo", 7).unwrap();
    assert_eq!(again.path.canonicalize().unwrap(), film.path.canonicalize().unwrap());
    assert_eq!(sh(&film.path, &["rev-parse", "HEAD"]), second, "{}", again.note);

    // What someone changed there stays, and the note says that it is behind.
    std::fs::write(film.path.join("b.txt"), "mine\n").unwrap();
    commit(&author, "b.txt", "fix, again\n", "again");
    publish();
    assert!(git::checkout_video(&repo, "repo", 7).unwrap().note.starts_with("Kept your local changes"));
    assert_eq!(std::fs::read_to_string(film.path.join("b.txt")).unwrap(), "mine\n");

    // On another branch, or on none, its folder still says what it is.
    sh(&film.path, &["checkout", "-q", "-f", "--detach"]);
    assert!(git::pull_request_checkout(&film.path).is_some());

    // The branch without its worktree: work that was left on it is not thrown away.
    sh(&film.path, &["checkout", "-q", "-f", "video/7"]);
    let mine = commit(&film.path, "mine.txt", "x\n", "mine");
    sh(&repo, &["worktree", "remove", "--force", film.path.to_str().unwrap()]);
    assert!(git::checkout_video(&repo, "repo", 7).unwrap_err().to_string().contains("has work of its own"));
    assert_eq!(sh(&repo, &["rev-parse", "video/7"]), mine);
    sh(&repo, &["branch", "-q", "-D", "video/7"]);
    assert_eq!(sh(&git::checkout_video(&repo, "repo", 7).unwrap().path, &["rev-parse", "HEAD"]), sh(&author, &["rev-parse", "HEAD"]));

    // Someone's own branch of that name, with a worktree and without one.
    sh(&author, &["push", "-q", "origin", "fix/x:refs/pull/8/head"]);
    sh(&repo, &["branch", "video/8", &start]);
    let refused = git::checkout_video(&repo, "repo", 8).unwrap_err().to_string();
    assert_eq!(refused, "The branch video/8 here has work of its own, and a film of pull request #8 needs that name. Rename it (git branch -m video/8 <new name>), then ask again.");
    let theirs = home.path().join("theirs");
    sh(&repo, &["worktree", "add", "-q", theirs.to_str().unwrap(), "video/8"]);
    assert!(git::checkout_video(&repo, "repo", 8).is_err());
    assert_eq!(sh(&theirs, &["rev-parse", "HEAD"]), start);
    assert!(!output(&repo, &["config", "branch.video/8.pushRemote"]).status.success(), "it can still be pushed");

    // A checkout that cannot be finished cannot be pushed from either.
    sh(&author, &["push", "-q", "origin", "fix/x:refs/pull/9/head"]);
    let taken = repo.join(".git").join("refs").join("glasscode").join("video").join("9");
    std::fs::create_dir_all(taken.join("in-the-way")).unwrap();
    std::fs::write(taken.join("in-the-way").join("file"), "x").unwrap();
    assert!(git::checkout_video(&repo, "repo", 9).is_err());
    assert!(!git::branch_exists(&repo, "video/9") || sh(&repo, &["config", "branch.video/9.pushRemote"]) == "video-only-do-not-push");
}
