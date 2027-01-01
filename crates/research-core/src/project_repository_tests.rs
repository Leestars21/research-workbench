use crate::{
    model_runs::fingerprint,
    project_repository::{git_command, run_git, RemoteRepository},
    test_support, Core,
};
use serde_json::{json, Value};
use std::{
    fs,
    path::PathBuf,
    time::{Duration, Instant},
};

const COMMIT: &str = "0123456789012345678901234567890123456789";

fn remote(repository: &str, readme: Option<&str>) -> RemoteRepository {
    RemoteRepository {
        metadata: json!({"private":false,"full_name":repository,"default_branch":"main","description":"fixture"}),
        commit: COMMIT.into(),
        readme: readme.map(str::to_string),
        warnings: vec![],
    }
}

fn project(core: &Core, temp: &tempfile::TempDir) -> Value {
    let directory = temp.path().join("execution");
    fs::create_dir(&directory).unwrap();
    core.call(
        "projects.save",
        json!({"name":"Repository test","workingDirectory":directory}),
    )
    .unwrap()
}

fn preview(core: &Core, project: &Value) -> Value {
    core.repository_preview_with(
        &json!({"projectId":project["id"],"repository":"owner/example"}),
        |name| Ok(remote(name, None)),
    )
    .unwrap()["preview"]
        .clone()
}

fn retoken(preview: &mut Value) {
    preview.as_object_mut().unwrap().remove("fingerprint");
    preview["fingerprint"] = json!(fingerprint(preview));
}

#[test]
fn project_repository_preview_is_read_only_and_rejects_unsafe_names() {
    let (temp, core) = test_support::core();
    let project = project(&core, &temp);
    let state = preview(&core, &project);
    assert_eq!(state["association"]["status"], "not-requested");
    assert_eq!(state["targetExists"], false);
    assert!(!PathBuf::from(state["targetPath"].as_str().unwrap()).exists());
    assert!(!temp.path().join("execution/repositories").exists());
    assert_eq!(
        core.call("projects.get", json!({"id":project["id"]}))
            .unwrap()["project"],
        project
    );
    for repository in [
        "owner/..",
        "owner/.",
        "owner/CON",
        "owner/repo:stream",
        "owner/repo/sub",
        "https://github.com/owner/repo",
        "owner/repo\\elsewhere",
    ] {
        assert!(
            core.repository_preview_with(
                &json!({"projectId":project["id"],"repository":repository}),
                |_| panic!("unsafe names must not reach network")
            )
            .is_err(),
            "{repository}"
        );
    }
}

#[test]
fn project_repository_paper_association_requires_project_membership_and_exact_doi() {
    let (temp, core) = test_support::core();
    let first = project(&core, &temp);
    let paper = core
        .save_paper(
            json!({"title":"A sufficiently long scientific paper title","doi":"10.1234/example"}),
        )
        .unwrap();
    let current=core.call("projects.save",json!({"id":first["id"],"expectedUpdatedAt":first["updatedAt"],"paperIds":[paper["id"]]})).unwrap();
    let args =
        json!({"projectId":current["id"],"repository":"owner/example","paperId":paper["id"]});
    let matching = core
        .repository_preview_with(&args, |name| {
            Ok(remote(name, Some("Citation DOI: 10.1234/example.")))
        })
        .unwrap();
    assert_eq!(matching["preview"]["association"]["status"], "matched");
    let prefix = core
        .repository_preview_with(&args, |name| {
            Ok(remote(name, Some("Another DOI: 10.1234/example-longer")))
        })
        .unwrap();
    assert_eq!(prefix["preview"]["association"]["status"], "unverified");
    assert!(core
        .repository_preview_with(
            &json!({"projectId":current["id"],"repository":"owner/example","paperId":"not-linked"}),
            |_| panic!("unlinked paper must not reach network")
        )
        .is_err());
}

#[test]
fn project_repository_confirmation_rechecks_workspace_target_version_and_head() {
    let (temp, core) = test_support::core();
    let project = project(&core, &temp);
    let original = preview(&core, &project);
    assert!(core
        .repository_clone_with(
            &json!({"preview":original}),
            |_| panic!(),
            |_, _, _| panic!()
        )
        .is_err());
    for field in [
        "targetPath",
        "workspaceId",
        "workingDirectory",
        "url",
        "commit",
    ] {
        let mut changed = original.clone();
        changed[field] = json!("invalid");
        retoken(&mut changed);
        assert!(
            core.repository_clone_with(
                &json!({"preview":changed,"confirmed":true}),
                |_| panic!("tamper must stop before network"),
                |_, _, _| panic!()
            )
            .is_err(),
            "{field}"
        );
    }
    let moved = core.repository_clone_with(
        &json!({"preview":original,"confirmed":true}),
        |name| {
            let mut value = remote(name, None);
            value.commit = "abcdefabcdefabcdefabcdefabcdefabcdefabcd".into();
            Ok(value)
        },
        |_, _, _| panic!(),
    );
    assert!(moved.unwrap_err().contains("HEAD"));
    assert!(!temp.path().join("execution/repositories").exists());
    core.call("projects.save",json!({"id":project["id"],"expectedUpdatedAt":project["updatedAt"],"description":"updated"})).unwrap();
    assert!(core
        .repository_clone_with(
            &json!({"preview":original,"confirmed":true}),
            |_| panic!(),
            |_, _, _| panic!()
        )
        .is_err());
}

#[test]
fn project_repository_existing_destination_never_overwrites() {
    let (temp, core) = test_support::core();
    let project = project(&core, &temp);
    let state = preview(&core, &project);
    let target = PathBuf::from(state["targetPath"].as_str().unwrap());
    fs::create_dir_all(&target).unwrap();
    fs::write(target.join("keep.txt"), b"original").unwrap();
    let result = core.repository_clone_with(
        &json!({"preview":state,"confirmed":true}),
        |_| panic!("existing destination must stop before network"),
        |_, _, _| panic!(),
    );
    assert!(result.unwrap_err().contains("不覆盖"));
    assert_eq!(fs::read(target.join("keep.txt")).unwrap(), b"original");
}

#[test]
fn project_repository_success_and_failure_metadata_survive_reopen() {
    let (temp, core) = test_support::core();
    let project = project(&core, &temp);
    let state = preview(&core, &project);
    let result = core
        .repository_clone_with(
            &json!({"preview":state,"confirmed":true}),
            |name| Ok(remote(name, None)),
            |target, _, _| {
                fs::write(target.join("README.md"), b"fixture source").unwrap();
                Ok(json!({"commit":COMMIT,"scriptsExecuted":false}))
            },
        )
        .unwrap();
    assert_eq!(result["cloned"], true);
    assert_eq!(result["metadataSaved"], true);
    assert!(result["importPath"].is_string());
    let project_id = project["id"].clone();
    let root = core.paths.root.clone();
    drop(core);
    let reopened = Core::open(root).unwrap();
    let saved = reopened
        .call("projects.get", json!({"id":project_id}))
        .unwrap()["project"]
        .clone();
    assert_eq!(saved["repositorySources"][0]["commit"], COMMIT);
    assert_eq!(saved["paperIds"], project["paperIds"]);
    let second = reopened
        .repository_preview_with(
            &json!({"projectId":saved["id"],"repository":"owner/failed"}),
            |name| Ok(remote(name, None)),
        )
        .unwrap()["preview"]
        .clone();
    let failed = reopened
        .repository_clone_with(
            &json!({"preview":second,"confirmed":true}),
            |name| Ok(remote(name, None)),
            |target, _, _| {
                fs::write(target.join("diagnostic.txt"), b"partial").unwrap();
                Err("fixture network failed".into())
            },
        )
        .unwrap();
    assert_eq!(failed["cloned"], false);
    assert_eq!(failed["metadataSaved"], true);
    assert_eq!(failed["repository"]["state"], "failed");
    assert!(
        PathBuf::from(failed["repository"]["targetPath"].as_str().unwrap())
            .join("diagnostic.txt")
            .exists()
    );
}

#[test]
fn project_repository_metadata_conflict_preserves_concurrent_project_edit() {
    let (temp, core) = test_support::core();
    let project = project(&core, &temp);
    let state = preview(&core, &project);
    let result=core.repository_clone_with(&json!({"preview":state,"confirmed":true}), |name|Ok(remote(name,None)),|target,_,_| {
        fs::write(target.join("README.md"),b"retained source").unwrap();
        core.call("projects.save",json!({"id":project["id"],"expectedUpdatedAt":project["updatedAt"],"description":"concurrent edit"})).unwrap();Ok(json!({"commit":COMMIT}))
    }).unwrap();
    assert_eq!(result["cloned"], true);
    assert_eq!(result["metadataSaved"], false);
    assert!(result["metadataError"].as_str().unwrap().contains("已保留"));
    assert_eq!(
        core.call("projects.get", json!({"id":project["id"]}))
            .unwrap()["project"]["description"],
        "concurrent edit"
    );
}

#[test]
fn project_repository_git_command_isolated_and_real_local_git_does_not_run_hooks() {
    let directory = tempfile::tempdir().unwrap();
    let target = directory.path();
    let command = git_command(target);
    let args = command
        .get_args()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    for required in [
        "credential.helper=",
        "protocol.allow=never",
        "protocol.https.allow=always",
        "submodule.recurse=false",
        "filter.lfs.process=",
    ] {
        assert!(args.iter().any(|arg| arg == required));
    }
    let env = command
        .get_envs()
        .map(|(key, value)| {
            (
                key.to_string_lossy().into_owned(),
                value.map(|value| value.to_string_lossy().into_owned()),
            )
        })
        .collect::<std::collections::BTreeMap<_, _>>();
    assert_eq!(env["GIT_CONFIG_NOSYSTEM"].as_deref(), Some("1"));
    assert_eq!(env["GIT_TERMINAL_PROMPT"].as_deref(), Some("0"));
    let deadline = Instant::now() + Duration::from_secs(30);
    run_git(target, &["init", "--template="], deadline).unwrap();
    fs::create_dir(target.join(".git/rwb-disabled-hooks")).unwrap();
    let hooks = target.join("dangerous-hooks");
    fs::create_dir(&hooks).unwrap();
    fs::write(
        hooks.join("pre-commit"),
        b"#!/bin/sh\necho executed > hook-marker\n",
    )
    .unwrap();
    run_git(
        target,
        &["config", "core.hooksPath", hooks.to_str().unwrap()],
        deadline,
    )
    .unwrap();
    run_git(
        target,
        &["config", "user.name", "Repository Fixture"],
        deadline,
    )
    .unwrap();
    run_git(
        target,
        &["config", "user.email", "fixture@example.invalid"],
        deadline,
    )
    .unwrap();
    fs::write(target.join("source.txt"), b"source").unwrap();
    run_git(target, &["add", "source.txt"], deadline).unwrap();
    run_git(target, &["commit", "-m", "fixture"], deadline).unwrap();
    assert!(!target.join("hook-marker").exists());
    assert_eq!(
        run_git(target, &["rev-parse", "--verify", "HEAD"], deadline)
            .unwrap()
            .trim()
            .len(),
        40
    );
}

#[cfg(windows)]
#[test]
fn project_repository_reparse_parent_rejected_without_writes() {
    let (temp, core) = test_support::core();
    let project = project(&core, &temp);
    let external = temp.path().join("external");
    fs::create_dir(&external).unwrap();
    let link = temp.path().join("execution/repositories");
    let status = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(link.to_string_lossy().replace('/', "\\"))
        .arg(external.to_string_lossy().replace('/', "\\"))
        .output()
        .unwrap();
    assert!(
        status.status.success(),
        "junction fixture: {}",
        String::from_utf8_lossy(&status.stderr)
    );
    assert!(core
        .repository_preview_with(
            &json!({"projectId":project["id"],"repository":"owner/example"}),
            |_| panic!()
        )
        .is_err());
    assert_eq!(fs::read_dir(&external).unwrap().count(), 0);
}

#[test]
fn project_repository_private_source_and_mineru_directory_rejected() {
    let (temp, core) = test_support::core();
    let project = project(&core, &temp);
    let state = preview(&core, &project);
    let rejected = core.repository_clone_with(
        &json!({"preview":state,"confirmed":true}),
        |name| {
            let mut value = remote(name, None);
            value.metadata["private"] = json!(true);
            Ok(value)
        },
        |_, _, _| panic!("private repository must not execute Git"),
    );
    assert!(rejected.unwrap_err().contains("公开身份"));
    assert!(!temp.path().join("execution/repositories").exists());
    core.put_setting("mineruRoot", &project["workingDirectory"])
        .unwrap();
    assert!(core
        .repository_preview_with(
            &json!({"projectId":project["id"],"repository":"owner/example"}),
            |_| panic!("protected source must not reach network")
        )
        .is_err());
    assert!(!temp.path().join("execution/repositories").exists());
}

#[test]
fn project_repository_git_timeout_stops_https_helper_and_returns_promptly() {
    let directory = tempfile::tempdir().unwrap();
    let target = directory.path();
    run_git(
        target,
        &["init", "--template="],
        Instant::now() + Duration::from_secs(10),
    )
    .unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("https://{}/repository.git", listener.local_addr().unwrap());
    run_git(
        target,
        &["remote", "add", "origin", &url],
        Instant::now() + Duration::from_secs(10),
    )
    .unwrap();
    let (stop, stopped) = std::sync::mpsc::channel();
    let server = std::thread::spawn(move || {
        let end = Instant::now() + Duration::from_secs(4);
        while Instant::now() < end {
            if let Ok((stream, _)) = listener.accept() {
                let _ = stopped.recv_timeout(Duration::from_secs(4));
                drop(stream);
                return;
            }
            if stopped.try_recv().is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    });
    let start = Instant::now();
    let result = run_git(
        target,
        &["fetch", "--no-recurse-submodules", "origin"],
        start + Duration::from_millis(500),
    );
    let elapsed = start.elapsed();
    let _ = stop.send(());
    server.join().unwrap();
    assert!(result.unwrap_err().contains("超时"));
    assert!(
        elapsed < Duration::from_secs(3),
        "helper pipes delayed return by {elapsed:?}"
    );
}
