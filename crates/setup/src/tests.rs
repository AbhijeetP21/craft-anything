//! End-to-end setup tests on a temporary home with fixture configs that carry comments.

use crate::plan::{apply_with, backup_path};
use crate::*;
use craft_anything_evidence::ToolError;
use std::path::{Path, PathBuf};

const CLAUDE: &str =
    "// Claude Code state\n{\n  \"numStartups\": 3, /* keep */\n  \"mcpServers\": {\n    \"other\": {\"command\": \"other-server\"}, // theirs\n  },\n}\n";
const CODEX: &str = "# Codex config\nmodel = \"o\" # chosen\n\n[mcp_servers.other]\ncommand = \"other-server\" # theirs\n";
const HERMES: &str = "# Hermes\nmodel: x # inline\nmcp_servers:\n  # friend\n  other:\n    command: other-server\n";

struct Fx {
    _dir: tempfile::TempDir,
    host: Host,
    cli: PathBuf,
}

fn fixture() -> Fx {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().to_path_buf();
    let mut host = Host::with_home(&home);
    host.os = Os::Linux;
    std::fs::create_dir_all(home.join(".claude")).unwrap();
    std::fs::write(home.join(".claude.json"), CLAUDE).unwrap();
    std::fs::create_dir_all(home.join(".codex")).unwrap();
    std::fs::write(home.join(".codex/config.toml"), CODEX).unwrap();
    std::fs::create_dir_all(home.join(".hermes")).unwrap();
    std::fs::write(home.join(".hermes/config.yaml"), HERMES).unwrap();
    std::fs::create_dir_all(home.join(".cursor")).unwrap(); // detected, no config yet
    let cli = home.join("bin").join("craft-anything-cli");
    std::fs::create_dir_all(cli.parent().unwrap()).unwrap();
    std::fs::write(&cli, "#!/bin/sh\n").unwrap();
    Fx { _dir: dir, host, cli }
}

fn req(fx: &Fx, clients: &[&str]) -> PlanRequest {
    PlanRequest {
        clients: clients.iter().map(|s| s.to_string()).collect(),
        all_detected: clients.is_empty(),
        command: vec![fx.cli.display().to_string(), "mcp".into()],
        include_skill: true,
    }
}

fn read(p: impl AsRef<Path>) -> String {
    std::fs::read_to_string(p).unwrap()
}

#[test]
fn detects_installed_clients() {
    let fx = fixture();
    let d = detected(&fx.host);
    for id in ["claude_code", "codex", "hermes", "cursor"] {
        assert!(d.contains(&id), "{id}");
    }
    assert!(!d.contains(&"windsurf"));
}

#[test]
fn full_setup_preserves_comments_backs_up_and_is_idempotent() {
    let fx = fixture();
    let h = &fx.host.home;
    let p = plan(&fx.host, &req(&fx, &[])).unwrap();
    assert!(!p.blocked);
    let kinds: Vec<(String, ActionKind)> = p.actions.iter().map(|a| (a.client.clone(), a.action)).collect();
    assert!(kinds.contains(&("cursor".into(), ActionKind::Create)));
    assert!(kinds.contains(&("codex".into(), ActionKind::Update)));
    assert!(p.actions.iter().find(|a| a.client == "codex").unwrap().preview.contains("+ "));
    // planning writes nothing
    assert_eq!(read(h.join(".codex/config.toml")), CODEX);

    let r = apply(&p);
    assert_eq!(r.status, "configured", "{r:?}");
    let claude = read(h.join(".claude.json"));
    assert!(claude.contains("// Claude Code state") && claude.contains("/* keep */") && claude.contains("// theirs"));
    let codex = read(h.join(".codex/config.toml"));
    assert!(codex.contains("# chosen") && codex.contains("# theirs") && codex.contains("startup_timeout_sec = 30"));
    let hermes = read(h.join(".hermes/config.yaml"));
    assert!(hermes.contains("# friend") && hermes.contains("enabled: true"));
    assert!(h.join(".cursor/mcp.json").exists());
    // backups hold the originals; created files get none
    assert_eq!(read(h.join(".codex/config.toml.craft-anything.backup")), CODEX);
    assert!(!h.join(".cursor/mcp.json.craft-anything.backup").exists());
    // skill landed in the shared folder and Claude Code's own
    assert!(h.join(".agents/skills/craft-anything/SKILL.md").exists());
    assert!(h.join(".claude/skills/craft-anything/SKILL.md").exists());
    assert!(h.join(".hermes/skills/craft-anything/SKILL.md").exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(std::fs::metadata(h.join(".codex/config.toml")).unwrap().permissions().mode() & 0o777, 0o600);
    }

    // Second run: nothing to do.
    let p2 = plan(&fx.host, &req(&fx, &[])).unwrap();
    assert_eq!(p2.change_count(), 0, "{:?}", p2.actions.iter().map(|a| (&a.client, a.action)).collect::<Vec<_>>());
    assert_eq!(apply(&p2).status, "unchanged");
    // With no scope, setup refreshes exactly the apps we already own.
    let refresh = plan(&fx.host, &PlanRequest { clients: vec![], all_detected: false, ..req(&fx, &[]) }).unwrap();
    assert_eq!(refresh.actions.len(), 4);

    // A new command updates; the first backup is never overwritten.
    let mut moved = req(&fx, &["codex"]);
    moved.command = vec!["/opt/new/craft-anything-cli".into(), "mcp".into()];
    let r = apply(&plan(&fx.host, &moved).unwrap());
    assert_eq!(r.status, "configured");
    assert_eq!(read(h.join(".codex/config.toml.craft-anything.backup")), CODEX);

    // Doctor sees the aligned registrations and the stale one.
    let rep = doctor(&fx.host, &DoctorRequest { cli_path: Some(fx.cli.clone()), self_test: false, engines: false, ..Default::default() });
    let get = |n: &str| rep.checks.iter().find(|c| c.name == n).unwrap().status;
    assert_eq!(get("registration:claude_code"), CheckStatus::Ok);
    assert_eq!(get("registration:codex"), CheckStatus::Fail); // points at a missing binary
    assert!(!rep.healthy);

    // Uninstall removes only ours and keeps comments and the other servers.
    let u = uninstall(&fx.host);
    assert_eq!(u.status, "removed", "{u:?}");
    let claude = read(h.join(".claude.json"));
    assert!(claude.contains("// theirs") && claude.contains("other-server") && !claude.contains("craft-anything-cli"));
    let codex = read(h.join(".codex/config.toml"));
    assert!(codex.contains("# theirs") && !codex.contains("craft-anything-cli"));
    let hermes = read(h.join(".hermes/config.yaml"));
    assert_eq!(hermes, HERMES);
    assert!(!h.join(".agents/skills/craft-anything/SKILL.md").exists());
    assert_eq!(uninstall(&fx.host).status, "nothing_to_remove");
}

#[test]
fn malformed_config_blocks_plan_and_uninstall() {
    let fx = fixture();
    let h = &fx.host.home;
    assert_eq!(apply(&plan(&fx.host, &req(&fx, &["cursor"])).unwrap()).status, "configured");
    std::fs::write(h.join(".codex/config.toml"), "model = [broken").unwrap();
    let p = plan(&fx.host, &req(&fx, &["codex", "claude_code"])).unwrap();
    assert!(p.blocked);
    assert_eq!(p.actions.iter().find(|a| a.client == "codex").unwrap().action, ActionKind::Invalid);
    let r = apply(&p);
    assert_eq!(r.status, "blocked");
    assert_eq!(read(h.join(".claude.json")), CLAUDE);
    let u = uninstall(&fx.host);
    assert_eq!(u.status, "blocked");
    assert!(read(h.join(".cursor/mcp.json")).contains("craft-anything-cli"));
}

/// #238: Pi's folder exists but its mcp.json doesn't yet; setup creates it. An empty file is
/// still refused.
#[test]
fn pi_config_is_created_when_missing() {
    let fx = fixture();
    let pi = fx.host.home.join(".pi/agent/mcp.json");
    std::fs::create_dir_all(pi.parent().unwrap()).unwrap();
    let p = plan(&fx.host, &req(&fx, &["pi"])).unwrap();
    assert!(!p.blocked, "{p:?}");
    assert_eq!(apply(&p).status, "configured");
    let v: serde_json::Value = serde_json::from_str(&read(&pi)).unwrap();
    assert_eq!(v["mcpServers"]["craft-anything"]["args"][0], "mcp");
    std::fs::write(&pi, "").unwrap();
    assert!(plan(&fx.host, &req(&fx, &["pi"])).unwrap().blocked);
}

#[test]
fn strict_json_client_rejects_comments() {
    let fx = fixture();
    let pi = fx.host.home.join(".pi/agent/mcp.json");
    std::fs::create_dir_all(pi.parent().unwrap()).unwrap();
    std::fs::write(&pi, "{ // nope\n}").unwrap();
    let p = plan(&fx.host, &req(&fx, &["pi"])).unwrap();
    assert!(p.blocked);
    std::fs::write(&pi, "{\"mcpServers\": {}}").unwrap();
    let p = plan(&fx.host, &req(&fx, &["pi"])).unwrap();
    assert!(!p.blocked);
    assert_eq!(apply(&p).status, "configured");
    let v: serde_json::Value = serde_json::from_str(&read(&pi)).unwrap();
    assert_eq!(v["mcpServers"]["craft-anything"]["type"], "stdio");
}

#[test]
fn failed_readback_rolls_everything_back() {
    let fx = fixture();
    let h = &fx.host.home;
    let p = plan(&fx.host, &req(&fx, &["claude_code", "cursor", "codex"])).unwrap();
    // Writes "succeed" but the third file's content is wrong, so its read-back fails.
    let calls = std::cell::Cell::new(0);
    let bad = |path: &Path, b: &[u8]| -> Result<(), ToolError> {
        calls.set(calls.get() + 1);
        if calls.get() == 3 { craft_anything_platform::write_atomic(path, b"[mcp_servers]\n") } else { craft_anything_platform::write_atomic(path, b) }
    };
    let r = apply_with(&p, &bad);
    assert_eq!(r.status, "failed");
    assert_eq!(read(h.join(".claude.json")), CLAUDE);
    assert_eq!(read(h.join(".codex/config.toml")), CODEX);
    assert!(!h.join(".cursor/mcp.json").exists(), "created file must be removed");
    assert!(r.results.iter().any(|x| x.outcome == Outcome::RolledBack));
    assert!(r.results.iter().any(|x| x.outcome == Outcome::Failed));
}

#[test]
fn file_changed_after_plan_is_refused() {
    let fx = fixture();
    let p = plan(&fx.host, &req(&fx, &["codex"])).unwrap();
    std::fs::write(fx.host.home.join(".codex/config.toml"), "# edited meanwhile\n").unwrap();
    let r = apply(&p);
    assert_eq!(r.status, "failed");
    assert_eq!(read(fx.host.home.join(".codex/config.toml")), "# edited meanwhile\n");
}

#[test]
fn unknown_client_and_manual_client() {
    let fx = fixture();
    let e = plan(&fx.host, &req(&fx, &["nope"])).unwrap_err();
    assert!(e.remediation.unwrap().contains("claude_code"));
    let p = plan(&fx.host, &req(&fx, &["dsh"])).unwrap();
    assert_eq!(p.actions[0].action, ActionKind::Manual);
    assert!(p.actions[0].remediation.is_some());
    assert!(!p.blocked);
    let p = plan(&fx.host, &req(&fx, &["claude-code"])).unwrap();
    assert_eq!(p.actions[0].client, "claude_code");
}

#[test]
fn foreign_entry_with_our_name_is_replaced_but_not_uninstalled() {
    let fx = fixture();
    let cursor = fx.host.home.join(".cursor/mcp.json");
    std::fs::write(&cursor, "{\"mcpServers\": {\"craft-anything\": {\"command\": \"npx\", \"args\": [\"something\"]}}}").unwrap();
    assert_eq!(uninstall(&fx.host).status, "nothing_to_remove");
    let p = plan(&fx.host, &req(&fx, &["cursor"])).unwrap();
    assert!(p.actions[0].reason.as_deref().unwrap_or_default().contains("replaced"));
}

#[test]
fn setup_keeps_a_crlf_config_crlf_and_a_second_run_changes_nothing() {
    let fx = fixture();
    let path = fx.host.home.join(".hermes/config.yaml");
    let crlf = HERMES.replace('\n', "\r\n");
    std::fs::write(&path, &crlf).unwrap();
    let r = req(&fx, &["hermes"]);
    assert_eq!(apply(&plan(&fx.host, &r).unwrap()).status, "configured");
    let after = read(&path);
    assert_eq!(after.matches('\n').count(), after.matches("\r\n").count(), "{after:?}");
    assert!(after.starts_with(&crlf), "the person's own lines are byte-identical: {after:?}");
    assert!(after.contains("craft-anything:\r\n"), "{after:?}");
    assert_eq!(plan(&fx.host, &r).unwrap().change_count(), 0);
    // A second run leaves the file byte for byte as it was.
    apply(&plan(&fx.host, &r).unwrap());
    assert_eq!(read(&path), after);
    // An LF file stays LF.
    std::fs::write(&path, HERMES).unwrap();
    assert_eq!(apply(&plan(&fx.host, &r).unwrap()).status, "configured");
    assert!(!read(&path).contains('\r'));
}

/// Repeated ids and aliases produce one write per client and an idempotent installation.
#[test]
fn repeated_client_ids_are_applied_once() {
    let fx = fixture();
    let request = req(&fx, &["claude_code", "claude-code", "codex", "claude_code"]);
    let plan = plan(&fx.host, &request).unwrap();
    assert_eq!(plan.actions.len(), 2);
    assert_eq!(plan.actions[0].client, "claude_code");
    assert_eq!(plan.actions[1].client, "codex");
    let report = apply(&plan);
    assert_eq!(report.status, "configured", "{report:?}");
    assert_eq!(report.results.len(), 2);
    assert!(report.results.iter().all(|r| r.outcome == Outcome::Configured));
    assert_eq!(apply(&crate::plan::plan(&fx.host, &request).unwrap()).status, "unchanged");
}

/// Make `link` a symbolic link to `target`. False when a Windows account may not create links
/// (that needs Developer Mode or an admin); anywhere else a failure fails the test.
fn linked(target: &Path, link: &Path) -> bool {
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(target, link);
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_file(target, link);
    #[cfg(windows)]
    if made.is_err() {
        eprintln!("skipped: this Windows account can't create symbolic links");
        return false;
    }
    made.unwrap();
    true
}

/// Move the Claude Code, Codex and Hermes fixtures to a folder of dotfiles and link to them from
/// where the apps look: (link, real file, text) for each.
fn dotfiles(fx: &Fx) -> Option<Vec<(PathBuf, PathBuf, &'static str)>> {
    let dots = fx.host.home.join("dotfiles");
    std::fs::create_dir_all(&dots).unwrap();
    let mut files = Vec::new();
    for (at, name, text) in
        [(".claude.json", "claude.json", CLAUDE), (".codex/config.toml", "codex.toml", CODEX), (".hermes/config.yaml", "hermes.yaml", HERMES)]
    {
        let (link, real) = (fx.host.home.join(at), dots.join(name));
        std::fs::rename(&link, &real).unwrap();
        if !linked(&real, &link) {
            return None;
        }
        files.push((link, real, text));
    }
    Some(files)
}

#[test]
fn a_linked_config_stays_a_link_through_setup_and_uninstall() {
    let fx = fixture();
    let Some(files) = dotfiles(&fx) else { return };
    let r = apply(&plan(&fx.host, &req(&fx, &["claude_code", "codex", "hermes"])).unwrap());
    assert_eq!(r.status, "configured", "{r:?}");
    for (link, real, text) in &files {
        assert_eq!(&std::fs::read_link(link).unwrap(), real);
        assert!(read(real).contains("craft-anything-cli"), "{real:?}");
        assert_eq!(&read(backup_path(link)), text);
    }
    assert_eq!(uninstall(&fx.host).status, "removed");
    for (link, real, _) in &files {
        assert_eq!(&std::fs::read_link(link).unwrap(), real);
        assert!(!read(real).contains("craft-anything-cli"), "{real:?}");
    }
}

#[test]
fn a_failed_setup_restores_the_file_a_link_leads_to() {
    let fx = fixture();
    let Some(files) = dotfiles(&fx) else { return };
    let p = plan(&fx.host, &req(&fx, &["claude_code", "codex"])).unwrap();
    let r = apply_with(&p, &|path, bytes| {
        if path.ends_with("codex.toml") {
            return Err(ToolError::invalid("disk full"));
        }
        craft_anything_platform::write_atomic_private(path, bytes)
    });
    assert_eq!(r.status, "failed", "{r:?}");
    for (link, real, text) in &files {
        assert_eq!(&std::fs::read_link(link).unwrap(), real);
        assert_eq!(&read(real), text);
    }
}

#[test]
fn a_config_link_that_leads_nowhere_is_left_alone() {
    let fx = fixture();
    let (link, away) = (fx.host.home.join(".cursor/mcp.json"), fx.host.home.join("away/mcp.json"));
    if !linked(&away, &link) {
        return;
    }
    let p = plan(&fx.host, &req(&fx, &["cursor"])).unwrap();
    assert!(p.blocked, "{p:?}");
    assert!(p.actions[0].reason.as_deref().is_some_and(|r| r.contains("is a link to")), "{p:?}");
    // The same when the link appears between the plan and the write.
    std::fs::remove_file(&link).unwrap();
    let p = plan(&fx.host, &req(&fx, &["cursor"])).unwrap();
    assert!(linked(&away, &link));
    assert_eq!(apply(&p).status, "failed");
    assert_eq!(std::fs::read_link(&link).unwrap(), away);
    assert_eq!(uninstall(&fx.host).status, "nothing_to_remove");
}
