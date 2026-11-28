//! Check wrapper arguments, installer defaults, and shared Docker toolchain pins.

mod common;
#[path = "../src/utils/test_child.rs"]
mod test_child;

use std::env;
use std::fs;
use std::path::Path;
use std::process::Command;

#[cfg(unix)]
use std::ffi::OsString;

use std::io::ErrorKind;
use std::mem;
use std::process::Output;

const CHILD_ENV: &str = "BLR_TEST_CHILD_PATH";
const CHILD_MARKER_ENV: &str = "BLR_TEST_CHILD_MARKER";
const CHILD_DISPATCH_TEST: &str = "test_child_dispatch_runs_exact_child_body";

/// The parent waits for one exact child test, and that child alone writes the marker.
#[test]
fn test_child_dispatch_runs_exact_child_body() {
    let Some(marker) = env::var_os(CHILD_MARKER_ENV) else {
        let marker_dir = tempfile::tempdir().expect("create child-dispatch marker directory");
        let marker = marker_dir.path().join("child-ran");
        let output = Command::new(env::current_exe().expect("test binary path"))
            .args(["--exact", CHILD_DISPATCH_TEST])
            .env(CHILD_MARKER_ENV, marker.as_os_str())
            .env_remove(CHILD_ENV)
            .output()
            .expect("start controlled child-dispatch test");
        test_child::assert_child_test_passed(&output, CHILD_DISPATCH_TEST);
        assert!(
            marker.is_file(),
            "the exact child test body created its marker"
        );
        return;
    };

    if test_child::run_if_parent(CHILD_DISPATCH_TEST) {
        return;
    }

    assert_eq!(
        env::var(CHILD_ENV).as_deref(),
        Ok(CHILD_DISPATCH_TEST),
        "only the exact child invocation reaches the test body"
    );
    fs::File::create_new(marker).expect("the exact child creates the marker once");
}

/// The native Linux Docker build context intentionally excludes this host-only fixture;
/// a full checkout must contain it so the deadline contract cannot silently skip.
#[cfg(target_os = "linux")]
#[test]
fn live_test_deadline_process_contract() {
    let root = common::repo_root();
    let fixture = root.join("scripts/run_live_tests_timeout_fixture_test.sh");
    if !fixture.is_file() {
        if !root.join(".git").exists() && !root.join(".docker/run.bash").is_file() {
            println!(
                "SKIP: live-test deadline fixture omitted from Docker build context; enforced by host tooling contract"
            );
            return;
        }
        panic!("scripts/run_live_tests_timeout_fixture_test.sh is missing from a full checkout");
    }
    let source = fs::read_to_string(&fixture)
        .expect("failed to read scripts/run_live_tests_timeout_fixture_test.sh");
    // The collector deadline, BLR_LIVE_TEST_JOBS validation and
    // the deadline measurements must stay in the executed fixture.
    for needle in [
        "hang-then-pass",
        "collect_live_tests.sh",
        "BLR_LIVE_TEST_JOBS must be a positive base-10 integer without leading zeroes",
        "FIXTURE_JOBS=2",
        "outcome=deadline status=137 wall_time=",
    ] {
        assert!(
            source.contains(needle),
            "live-test deadline fixture lost coverage marker {needle:?}"
        );
    }
    let output = common::bash()
        .arg(&fixture)
        .output()
        .expect("failed to spawn scripts/run_live_tests_timeout_fixture_test.sh");
    common::assert_fixture_passed(
        &output,
        "scripts/run_live_tests_timeout_fixture_test.sh",
        "live test deadline fixture passed",
    );
}

/// Returns the check count from a `<probe>: all <count> checks passed` summary line, the
/// completion marker the wrapper probe prints only after every check in that section ran.
fn passed_check_count(stdout: &str, probe: &str) -> Option<u32> {
    let summaries: Vec<u32> = stdout
        .lines()
        .filter_map(|line| {
            line.strip_prefix(probe)?
                .strip_prefix(": all ")?
                .strip_suffix(" checks passed")?
                .parse()
                .ok()
        })
        .collect();
    match summaries.as_slice() {
        [count] if *count > 0 => Some(*count),
        _ => None,
    }
}

/// Negative control for the shared fixture check: a launcher that exits 0 without running the
/// fixture, a marker embedded in a longer line, and a marker printed by a failing run are all
/// rejected; only the exact marker line from a successful run passes.
#[cfg(unix)]
#[test]
fn fixture_completion_check_rejects_exit_status_without_its_marker() {
    let run = |program: &str| {
        Command::new(program)
            .output()
            .unwrap_or_else(|error| panic!("failed to spawn {program}: {error}"))
    };
    let (silent, failed) = (run("true"), run("false"));
    let with_stdout = |output: &Output, stdout: &str| Output {
        status: output.status,
        stdout: stdout.as_bytes().to_vec(),
        stderr: Vec::new(),
    };
    let marker = "fixture: PASS";
    for (label, rejected) in [
        ("zero-exit no-op", with_stdout(&silent, "")),
        (
            "marker inside a longer line",
            with_stdout(&silent, "fixture: PASS (partial)\n"),
        ),
        (
            "marker from a failing run",
            with_stdout(&failed, "fixture: PASS\n"),
        ),
    ] {
        let result = common::validate_fixture_passed(&rejected, label, marker);
        assert!(
            result.is_err(),
            "{label} satisfied the fixture completion check"
        );
    }
    common::assert_fixture_passed(
        &with_stdout(&silent, "setup\nfixture: PASS\n"),
        "exact marker",
        marker,
    );
}

/// Negative control for [`passed_check_count`]: only one exact summary with a positive count
/// is a completion marker.
#[test]
fn wrapper_summary_requires_one_exact_positive_count() {
    assert_eq!(passed_check_count("p: all 3 checks passed\n", "p"), Some(3));
    for rejected in [
        "",
        "p: all 0 checks passed\n",
        "p: all 3 checks passed\np: all 3 checks passed\n",
        "# p: all 3 checks passed\n",
        "p: all 3 checks passed (1 skipped)\n",
        "q: all 3 checks passed\n",
    ] {
        assert_eq!(passed_check_count(rejected, "p"), None, "{rejected:?}");
    }
}

/// Runs `scripts/check_wrapper_args.sh`: every wrapper, invoked with
/// `BLR_WRAPPER_DRY_RUN=true`, must deliver an argument containing whitespace, an
/// armed glob, and a quote character as exactly one verbatim argv element.
#[test]
fn wrapper_argument_paths_preserve_boundaries() {
    let root = common::repo_root();
    if !root.join(".git").exists() && !root.join(".docker/run.bash").is_file() {
        println!(
            "SKIP: .docker wrappers absent (dockerignored build context); \
             enforced by the host gate on a full checkout"
        );
        return;
    }
    let probe = root.join("scripts/check_wrapper_args.sh");
    assert!(probe.is_file(), "scripts/check_wrapper_args.sh is missing");
    let output = common::bash()
        .arg(&probe)
        .output()
        .expect("failed to spawn bash for scripts/check_wrapper_args.sh");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "wrapper argument-path probe failed ({}):\n--- stdout ---\n{stdout}--- stderr ---\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr),
    );
    // The probe runs the argument-path section, then the security negatives; each prints one
    // positive-count summary after its last check, and the security summary ends the run.
    assert!(
        passed_check_count(&stdout, "wrapper argument-path probe").is_some(),
        "wrapper probe exited successfully without its argument-path completion marker:\n{stdout}"
    );
    let security = passed_check_count(&stdout, "wrapper security probe").unwrap_or_else(|| {
        panic!(
            "wrapper probe exited successfully without its security completion marker:\n{stdout}"
        )
    });
    assert_eq!(
        stdout.lines().last(),
        Some(format!("wrapper security probe: all {security} checks passed").as_str()),
        "the security completion marker must end the wrapper probe"
    );
}

/// Local container and installer security is exercised without a Docker daemon or host mutation.
/// The probe owns the synthetic context and fake installer boundary, so this remains an offline
/// host contract rather than an assertion over a live machine's devices or credentials.
#[test]
fn local_container_security_contract() {
    let root = common::repo_root();
    if !root.join(".docker/run.bash").is_file() {
        println!(
            "SKIP: local container security files absent (dockerignored build context); \
             enforced by the host gate on a full checkout"
        );
        return;
    }
    let probe = root.join("scripts/check_local_security.sh");
    assert!(
        probe.is_file(),
        "scripts/check_local_security.sh is missing"
    );
    let output = common::bash()
        .arg(&probe)
        .output()
        .expect("failed to spawn scripts/check_local_security.sh");
    common::assert_fixture_passed(
        &output,
        "scripts/check_local_security.sh",
        "local security probe: all checks passed",
    );
}

/// The context oracle is required evidence, not an optional convenience check. A fake Docker
/// binary that cannot answer `buildx version` must therefore make the security probe fail rather
/// than turning an unavailable context inventory into a green result.
#[cfg(unix)]
#[test]
fn local_container_security_requires_buildx_context_evidence() {
    let root = common::repo_root();
    if !root.join(".docker/run.bash").is_file() {
        return;
    }
    let probe = root.join("scripts/check_local_security.sh");
    let fake_bin = tempfile::tempdir().expect("fake Docker tempdir");
    let fake_docker = fake_bin.path().join("docker");
    common::install_executable(&fake_docker, "#!/usr/bin/env bash\nexit 91\n");

    let mut path = OsString::from(fake_bin.path());
    path.push(":");
    path.push(env::var_os("PATH").unwrap_or_default());
    let output = common::bash()
        .arg(&probe)
        .env("PATH", path)
        .output()
        .expect("failed to spawn context-unavailable security probe");
    assert!(
        !output.status.success(),
        "context probe must fail when Docker/buildx is unavailable"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Docker context oracle is unavailable"),
        "context-unavailable failure must be explicit; stderr was:\n{stderr}"
    );
}

/// Dockerfile instructions are joined across Docker's `\\` continuations before shell parsing.
/// The policy scanner only consumes parsed instructions, so strings in comments, `FROM`-looking
/// `RUN echo` decoys, and source text outside an actual command cannot satisfy a pin.
#[derive(Debug)]
struct DockerInstruction {
    keyword: String,
    body: String,
}

fn docker_instructions(dockerfile: &str) -> Result<Vec<DockerInstruction>, String> {
    let mut instructions = Vec::new();
    let mut current: Option<String> = None;

    for raw in dockerfile.lines() {
        let trimmed = raw.trim_end();
        let leading = trimmed.trim_start();
        if leading.is_empty() || leading.starts_with('#') {
            continue;
        }
        let line = current.get_or_insert_with(String::new);
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(leading);
        if trimmed.ends_with('\\') {
            line.pop();
            continue;
        }

        let line = current.take().expect("current Dockerfile instruction");
        let mut fields = line.split_whitespace();
        let keyword = fields
            .next()
            .ok_or_else(|| "Dockerfile instruction has no keyword".to_owned())?
            .to_ascii_uppercase();
        let body = line
            .split_once(char::is_whitespace)
            .map_or_else(String::new, |(_, body)| body.trim().to_owned());
        instructions.push(DockerInstruction { keyword, body });
    }

    if current.is_some() {
        return Err("Dockerfile ends inside a continued instruction".into());
    }
    Ok(instructions)
}

/// Tokens from a shell command. Quotes are removed while separators remain separate tokens.
fn shell_tokens(script: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quote = None;
    let mut chars = script.chars().peekable();

    let flush = |tokens: &mut Vec<String>, current: &mut String| {
        if !current.is_empty() {
            tokens.push(mem::take(current));
        }
    };

    while let Some(character) = chars.next() {
        if let Some(active_quote) = quote {
            if character == active_quote {
                quote = None;
            } else if active_quote == '"' && character == '\\' {
                if let Some(escaped) = chars.next() {
                    current.push(escaped);
                }
            } else {
                current.push(character);
            }
            continue;
        }

        match character {
            '\'' | '"' => quote = Some(character),
            character if character.is_whitespace() => flush(&mut tokens, &mut current),
            '\\' => {
                if let Some(escaped) = chars.next()
                    && escaped != '\n'
                {
                    current.push(escaped);
                }
            }
            '&' if chars.peek() == Some(&'&') => {
                chars.next();
                flush(&mut tokens, &mut current);
                tokens.push("&&".into());
            }
            '|' if chars.peek() == Some(&'|') => {
                chars.next();
                flush(&mut tokens, &mut current);
                tokens.push("||".into());
            }
            '|' => {
                flush(&mut tokens, &mut current);
                tokens.push("|".into());
            }
            ';' | '(' | ')' => {
                flush(&mut tokens, &mut current);
                tokens.push(character.to_string());
            }
            _ => current.push(character),
        }
    }
    flush(&mut tokens, &mut current);
    tokens
}

fn shell_commands(script: &str) -> Vec<Vec<String>> {
    let mut commands = Vec::new();
    let mut current = Vec::new();
    for token in shell_tokens(script) {
        if matches!(token.as_str(), ";" | "&&" | "||" | "|" | "(" | ")") {
            if !current.is_empty() {
                commands.push(mem::take(&mut current));
            }
        } else {
            current.push(token);
        }
    }
    if !current.is_empty() {
        commands.push(current);
    }
    commands
}

fn assignment(token: &str) -> bool {
    let Some(equal) = token.find('=') else {
        return false;
    };
    equal > 0
        && token[..equal]
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '_')
}

fn command_start(command: &[String]) -> Option<usize> {
    let mut index = 0;
    while command.get(index).is_some_and(|token| assignment(token)) {
        index += 1;
    }
    if command.get(index).is_some_and(|token| token == "env") {
        index += 1;
        while command
            .get(index)
            .is_some_and(|token| assignment(token) || token.starts_with('-'))
        {
            index += 1;
        }
    }
    if command
        .get(index)
        .is_some_and(|token| token == "command" || token == "exec")
    {
        index += 1;
    }
    (index < command.len()).then_some(index)
}

fn basename(command: &str) -> &str {
    command.rsplit('/').next().unwrap_or(command)
}

fn command_name(command: &[String]) -> Option<&str> {
    command_start(command).map(|index| basename(&command[index]))
}

fn wrapped_script(command: &[String]) -> Option<&str> {
    let start = command_start(command)?;
    let name = command_name(command)?;
    if !matches!(name, "bash" | "dash" | "sh" | "zsh") {
        return None;
    }
    command[start + 1..]
        .iter()
        .position(|token| {
            token == "-c"
                || (token.starts_with('-') && !token.starts_with("--") && token[1..].contains('c'))
        })
        .and_then(|offset| command.get(start + 1 + offset + 1))
        .map(String::as_str)
}

fn collect_run_commands(
    script: &str,
    instruction_index: usize,
    depth: usize,
    commands: &mut Vec<(usize, Vec<String>)>,
) {
    if depth > 8 {
        return;
    }
    for command in shell_commands(script) {
        let nested = wrapped_script(&command).map(str::to_owned);
        commands.push((instruction_index, command));
        if let Some(nested) = nested {
            collect_run_commands(&nested, instruction_index, depth + 1, commands);
        }
    }
}

fn run_commands(instructions: &[DockerInstruction]) -> Vec<(usize, Vec<String>)> {
    let mut commands = Vec::new();
    for (instruction_index, instruction) in instructions.iter().enumerate() {
        if instruction.keyword == "RUN" {
            collect_run_commands(&instruction.body, instruction_index, 0, &mut commands);
        }
    }
    commands
}

fn command_has(command: &[String], value: &str) -> bool {
    command.iter().any(|token| token == value)
}

fn command_has_pair(command: &[String], first: &str, second: &str) -> bool {
    command
        .windows(2)
        .any(|window| window[0] == first && window[1] == second)
}

fn apt_install_blocks(dockerfile: &str, context: &str) -> Result<Vec<Vec<String>>, String> {
    let instructions = docker_instructions(dockerfile)?;
    let commands = run_commands(&instructions);
    let mut blocks = Vec::new();

    for (_, command) in commands {
        let Some(start) = command_start(&command) else {
            continue;
        };
        if basename(&command[start]) != "apt-get"
            || command.get(start + 1).map(String::as_str) != Some("install")
        {
            continue;
        }
        let args = &command[start + 2..];
        if !args.iter().any(|token| token == "-y") {
            return Err(format!("{context}: apt install lacks noninteractive -y"));
        }
        let Some(no_recommends) = args
            .iter()
            .position(|token| token == "--no-install-recommends")
        else {
            return Err(format!(
                "{context}: apt install lacks --no-install-recommends"
            ));
        };
        let packages: Vec<String> = args[no_recommends + 1..].to_vec();
        if packages.is_empty() {
            return Err(format!("{context}: apt install has no direct packages"));
        }
        for package in &packages {
            if package.starts_with('-') {
                return Err(format!(
                    "{context}: apt install has an option after its package list: {package:?}"
                ));
            }
            if package
                .split_once('=')
                .is_none_or(|(_, version)| version.is_empty())
            {
                return Err(format!(
                    "{context}: apt install contains unversioned package {package:?}"
                ));
            }
        }
        blocks.push(packages);
    }

    if blocks.is_empty() {
        return Err(format!("{context}: found no executable apt install blocks"));
    }
    Ok(blocks)
}

/// First `FROM` image reference of a Dockerfile.
///
/// # Panics
///
/// Panics if instructions end inside a continued line, or the first `FROM` has no image
/// reference, including when no `FROM` exists.
fn base_image(dockerfile: &str, context: &str) -> String {
    docker_instructions(dockerfile)
        .unwrap_or_else(|error| panic!("{context}: {error}"))
        .into_iter()
        .find(|instruction| instruction.keyword == "FROM")
        .and_then(|instruction| {
            instruction
                .body
                .split_whitespace()
                .find(|field| !field.starts_with("--"))
                .map(str::to_owned)
        })
        .unwrap_or_else(|| panic!("{context}: no FROM line"))
}

const UBUNTU_IMAGE: &str =
    "ubuntu:26.10@sha256:29ac5e68db830ab61b7d77c1ffdb78c73f0631de88a5d77bf4399868f64f38dd";
const UBUNTU_SNAPSHOT: &str = "20261124T184909Z";
/// Both Debian archives of the wheel image. An exact snapshot run rather than a round time: the
/// CDN had cached `20261124T184319Z` on the current imports; this fixes both trixie archives and
/// the wheel image pins `ca-certificates` `20250419+deb13u1`.
const DEBIAN_SNAPSHOT: &str = "20261124T184319Z";
const BLENDER_COMMIT: &str = "02f0899d78e374b63e7181d9061e1f7ab03419cc";
const BLENDER_LIB_COMMIT: &str = "e92f1a54a92c774fbeb0cf51c4652bc510d9a50a";
const RUSTUP_INIT_SHA256: &str = "b1c8cb14e30889e7e2999e6b69e62d9e9b9ffc0f4df8180564d306d9680e6c55";
const RUSTUP_INIT_URL: &str =
    "https://static.rust-lang.org/rustup/archive/1.29.3/x86_64-unknown-linux-gnu/rustup-init";
const DOCKERFILE_FRONTEND: &str = "# syntax=docker/dockerfile:1@sha256:572cebbc2b15e6f84c077742952674889cb63cd5e9b80abdffcbe587b6f19183";
const WHEEL_IMAGE: &str = "python:3.13.18-slim-trixie@sha256:7249d5587b78209a006dc4a3b5340678f84ea729239193aa559962cd8c1fce50";
const APT_KEYRING: &str = "signed-by=/usr/share/keyrings/ubuntu-archive-keyring.gpg";
const APT_SNAPSHOT_PREFIX: &str = "https://snapshot.ubuntu.com/ubuntu/";

fn expected_apt_sources() -> [String; 3] {
    [
        format!(
            "deb [{APT_KEYRING}] {APT_SNAPSHOT_PREFIX}{UBUNTU_SNAPSHOT} stonking main restricted universe multiverse"
        ),
        format!(
            "deb [{APT_KEYRING}] {APT_SNAPSHOT_PREFIX}{UBUNTU_SNAPSHOT} stonking-updates main restricted universe multiverse"
        ),
        format!(
            "deb [{APT_KEYRING}] {APT_SNAPSHOT_PREFIX}{UBUNTU_SNAPSHOT} stonking-security main restricted universe multiverse"
        ),
    ]
}

fn read_docker_recipe(path: &Path, context: &str) -> Option<String> {
    match fs::read_to_string(path) {
        Ok(contents) => Some(contents),
        Err(error) if error.kind() == ErrorKind::NotFound => {
            println!(
                "SKIP: {context} absent from Docker build context; enforced by the host checkout"
            );
            None
        }
        Err(error) => panic!("failed to read {}: {error}", path.display()),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BlenderSourcePolicy {
    Required,
    NotRequired,
}

/// Supply-chain policy oracle for a Docker recipe.  It intentionally consumes recipe text so
/// the negative fixtures below exercise the same seam as the repository files and catch a future
/// deletion of a digest, version, commit, or artifact verification step.
fn docker_recipe_policy(
    dockerfile: &str,
    blender_source: BlenderSourcePolicy,
) -> Result<(), String> {
    let first_nonempty = dockerfile
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty());
    if first_nonempty != Some(DOCKERFILE_FRONTEND) {
        return Err("Dockerfile frontend syntax image is not digest pinned".into());
    }
    let instructions = docker_instructions(dockerfile)?;
    let from_lines: Vec<&DockerInstruction> = instructions
        .iter()
        .filter(|instruction| instruction.keyword == "FROM")
        .collect();
    if from_lines.is_empty() {
        return Err("recipe has no FROM line".into());
    }
    for instruction in from_lines {
        let fields: Vec<&str> = instruction.body.split_whitespace().collect();
        if !fields.contains(&"--platform=linux/amd64") {
            return Err(format!(
                "FROM lacks explicit linux/amd64 platform: {}",
                instruction.body
            ));
        }
        if !fields.contains(&UBUNTU_IMAGE) {
            return Err(format!(
                "FROM is not the locked Ubuntu image: {}",
                instruction.body
            ));
        }
    }

    let commands = run_commands(&instructions);
    let source_lines: Vec<&str> = commands
        .iter()
        .filter(|(_, command)| {
            command_name(command) == Some("printf")
                && command_has_pair(
                    command,
                    ">",
                    "/etc/apt/sources.list.d/blr-ubuntu-snapshot.list",
                )
        })
        .flat_map(|(_, command)| {
            command
                .iter()
                .map(String::as_str)
                .filter(|token| token.starts_with("deb "))
        })
        .collect();
    let expected_sources = expected_apt_sources();
    for source in &source_lines {
        if source.contains("archive.ubuntu.com") || source.contains("security.ubuntu.com") {
            return Err("recipe retains a mutable Ubuntu archive source".into());
        }
        if source.contains(APT_SNAPSHOT_PREFIX) && !source.contains(UBUNTU_SNAPSHOT) {
            return Err("recipe mixes Ubuntu Snapshot IDs".into());
        }
    }
    for expected in &expected_sources {
        if !source_lines.iter().any(|source| source == expected) {
            return Err(format!("recipe lacks signed fixed apt source {expected:?}"));
        }
    }
    if !commands.iter().any(|(_, command)| {
        command_name(command) == Some("rm")
            && command_has(command, "-f")
            && command_has(command, "/etc/apt/sources.list")
            && command_has(command, "/etc/apt/sources.list.d/*.sources")
    }) {
        return Err("recipe leaves the base image's mutable apt sources enabled".into());
    }
    if !commands.iter().any(|(_, command)| {
        command_name(command) == Some("apt-get")
            && command_has(command, "update")
            && command_has(command, "Acquire::AllowInsecureRepositories=false")
            && command_has(
                command,
                "Acquire::AllowDowngradeToInsecureRepositories=false",
            )
    }) {
        return Err("apt metadata signature checks are not fail-closed".into());
    }
    apt_install_blocks(dockerfile, "Docker recipe")?;

    if blender_source == BlenderSourcePolicy::Required {
        let Some(clone_position) = commands.iter().position(|(_, command)| {
            command_name(command) == Some("git")
                && command_has(command, "clone")
                && command_has(command, "--depth")
                && command_has(command, "1")
                && command_has(command, "--branch")
                && command_has(command, "v5.3.0")
                && command_has(command, "https://projects.blender.org/blender/blender.git")
        }) else {
            return Err("recipe lacks the pinned Blender v5.3.0 clone".into());
        };
        let Some(source_position) = commands.iter().position(|(_, command)| {
            command_name(command) == Some("test")
                && command_has(command, "$(git rev-parse HEAD)")
                && command_has(command, "=")
                && command_has(command, BLENDER_COMMIT)
        }) else {
            return Err("recipe lacks the pinned Blender source commit check".into());
        };
        if source_position <= clone_position {
            return Err("Blender source commit is checked before the pinned clone".into());
        }
        let Some(update_position) = commands.iter().position(|(_, command)| {
            command_name(command) == Some("make") && command_has(command, "update")
        }) else {
            return Err("recipe lacks the Blender make update step".into());
        };
        if update_position <= source_position {
            return Err("Blender library update runs before the source commit check".into());
        }
        let Some(library_position) = commands.iter().position(|(_, command)| {
            command_name(command) == Some("test")
                && command_has(command, "$(git -C lib/linux_x64 rev-parse HEAD)")
                && command_has(command, "=")
                && command_has(command, BLENDER_LIB_COMMIT)
        }) else {
            return Err("recipe lacks the pinned Blender linux_x64 commit check".into());
        };
        if library_position <= update_position {
            return Err("Blender library commit is checked before make update".into());
        }
        let Some((lfs_position, (lfs_instruction, _))) =
            commands.iter().enumerate().find(|(_, (_, command))| {
                command_name(command) == Some("git")
                    && command_has(command, "lfs")
                    && command_has(command, "fsck")
                    && command_has(command, "--objects")
                    && command_has(command, "--pointers")
            })
        else {
            return Err("recipe lacks Git LFS object and pointer integrity checks".into());
        };
        if lfs_position <= library_position {
            return Err("Git LFS integrity check runs before the pinned library check".into());
        }
        if !commands.iter().any(|(instruction, command)| {
            instruction == lfs_instruction
                && command_name(command) == Some("cd")
                && command_has(command, "lib/linux_x64")
        }) {
            return Err("Git LFS integrity check is not scoped to lib/linux_x64".into());
        }
    }

    let rustup_present = blender_source == BlenderSourcePolicy::Required
        || commands
            .iter()
            .any(|(_, command)| command.iter().any(|token| token.contains("rustup")));
    if rustup_present {
        let rustup_run = commands.iter().enumerate().find(|(_, (_, command))| {
            command_name(command) == Some("curl") && command_has(command, RUSTUP_INIT_URL)
        });
        let Some((curl_position, (rustup_instruction, curl))) = rustup_run else {
            return Err("Rust installer URL is not downloaded by an executable curl".into());
        };
        if !curl
            .iter()
            .any(|token| token.contains("rustup_tmp") && token.contains("rustup-init"))
        {
            return Err("Rust installer is not downloaded to the temporary path".into());
        }
        let Some(temp_position) = commands.iter().position(|(_, command)| {
            command.first().is_some_and(|token| {
                token.starts_with("rustup_tmp=") && token.contains("$(mktemp -d)")
            })
        }) else {
            return Err("Rust installer temporary directory is not created".into());
        };
        if temp_position > curl_position {
            return Err("Rust installer downloads before creating its temporary directory".into());
        }
        let Some((hash_position, (hash_instruction, hash_command))) =
            commands.iter().enumerate().find(|(_, (_, command))| {
                command_name(command) == Some("printf") && command_has(command, RUSTUP_INIT_SHA256)
            })
        else {
            return Err("Rust installer checksum verification is missing".into());
        };
        if !hash_command
            .iter()
            .any(|token| token.contains("rustup_tmp") && token.contains("rustup-init"))
        {
            return Err("Rust checksum does not name the downloaded installer".into());
        }
        let Some((verify_position, (verify_instruction, _))) =
            commands.iter().enumerate().find(|(_, (_, command))| {
                command_name(command) == Some("sha256sum") && command_has(command, "--check")
            })
        else {
            return Err("Rust installer checksum verification is missing".into());
        };
        if *verify_instruction != *hash_instruction || verify_position != hash_position + 1 {
            return Err("Rust installer checksum is not piped to sha256sum".into());
        }
        let Some(execute_position) = commands.iter().position(|(_, command)| {
            command_name(command) == Some("rustup-init")
                && command_has(command, "--no-modify-path")
                && command_has(command, "--default-toolchain")
                && command_has(command, "1.92.0")
        }) else {
            return Err("Rust installer execution is not pinned to Rust 1.92.0".into());
        };
        if verify_position >= execute_position {
            return Err("Rust installer executes before its hash is verified".into());
        }
        let Some(rustc_position) = commands.iter().position(|(_, command)| {
            command_name(command) == Some("rustc") && command_has(command, "--version")
        }) else {
            return Err("Rust 1.92.0 version assertion is missing".into());
        };
        if rustc_position <= execute_position
            || !commands
                .iter()
                .skip(rustc_position + 1)
                .any(|(_, command)| {
                    command_name(command) == Some("grep") && command_has(command, "rustc 1.92.0 ")
                })
        {
            return Err("Rust version assertion does not prove exact 1.92.0".into());
        }
        let Some(path_position) = instructions.iter().position(|instruction| {
            instruction.keyword == "ENV"
                && instruction.body.contains("PATH=")
                && instruction.body.contains("cargo/bin")
        }) else {
            return Err("Rust PATH is not declared".into());
        };
        if path_position > *rustup_instruction {
            return Err("Rust PATH is declared after rustup execution".into());
        }
    }

    for (_, command) in &commands {
        if command_name(command) == Some("cargo") && !command_has(command, "--locked") {
            return Err(format!(
                "continuous Cargo command lacks --locked: {}",
                command.join(" ")
            ));
        }
    }
    Ok(())
}

#[test]
fn docker_supply_chain_recipes_are_pinned() {
    let root = common::repo_root();
    let Some(root_text) = read_docker_recipe(&root.join("Dockerfile"), "Dockerfile") else {
        return;
    };
    let Some(tool_text) = read_docker_recipe(
        &root.join("crates/blr_sys/tools/Dockerfile.blr"),
        "Dockerfile.blr",
    ) else {
        return;
    };
    docker_recipe_policy(&root_text, BlenderSourcePolicy::Required)
        .expect("root Dockerfile supply-chain policy");
    docker_recipe_policy(&tool_text, BlenderSourcePolicy::NotRequired)
        .expect("Dockerfile.blr supply-chain policy");
}

#[test]
fn wheel_snapshot_ignores_expiry_but_keeps_signature_checks() {
    let root = common::repo_root();
    let Some(wheel_text) =
        read_docker_recipe(&root.join(".docker/Dockerfile.wheel"), "Dockerfile.wheel")
    else {
        return;
    };
    let first_nonempty = wheel_text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty());
    assert_eq!(
        first_nonempty,
        Some(DOCKERFILE_FRONTEND),
        "wheel Dockerfile frontend must be digest pinned"
    );
    let instructions = docker_instructions(&wheel_text).expect("wheel Dockerfile instructions");
    let from_lines: Vec<_> = instructions
        .iter()
        .filter(|instruction| instruction.keyword == "FROM")
        .collect();
    assert_eq!(from_lines.len(), 2, "wheel Dockerfile stage count");
    let base_fields: Vec<&str> = from_lines[0].body.split_whitespace().collect();
    assert!(
        base_fields.contains(&"--platform=linux/amd64"),
        "wheel base image must target linux/amd64"
    );
    assert!(
        base_fields.contains(&WHEEL_IMAGE),
        "wheel base image must retain its exact digest pin"
    );
    assert!(
        base_fields
            .windows(2)
            .any(|pair| pair == [WHEEL_IMAGE, "AS"]),
        "wheel base image must define the runtime stage"
    );
    assert_eq!(
        from_lines[1].body.trim(),
        "runtime AS test",
        "wheel test stage must inherit the pinned runtime stage"
    );
    let commands = run_commands(&instructions);
    let updates: Vec<_> = commands
        .iter()
        .filter(|(_, command)| {
            command_name(command) == Some("apt-get") && command_has(command, "update")
        })
        .collect();
    assert_eq!(
        updates.len(),
        1,
        "wheel recipe must have one apt metadata update"
    );
    let update = &updates[0].1;
    assert!(
        command_has(update, "Acquire::Check-Valid-Until=false"),
        "archived Debian snapshot expiry must be ignored"
    );
    for signature_policy in [
        "Acquire::AllowInsecureRepositories=false",
        "Acquire::AllowDowngradeToInsecureRepositories=false",
    ] {
        assert!(
            command_has(update, signature_policy),
            "apt signature policy must remain fail-closed: {signature_policy}"
        );
    }
    assert!(
        !update
            .iter()
            .any(|token| token.contains("AllowInsecureRepositories=true")),
        "wheel recipe must not enable insecure Debian repositories"
    );
    assert!(
        wheel_text.contains(&format!(
            "snapshot.debian.org/archive/debian/{DEBIAN_SNAPSHOT}"
        )) && wheel_text.contains(&format!(
            "snapshot.debian.org/archive/debian-security/{DEBIAN_SNAPSHOT}"
        )),
        "wheel recipe must retain both pinned Debian snapshots"
    );
}

/// Retry count every image apt fetch must carry. The 2026-11-11 `snapshot.ubuntu.com` outage
/// exhausted apt's default retries on five consecutive builds.
const APT_RETRIES: &str = "Acquire::Retries=8";

/// Counts the `apt-get update` and `apt-get install` commands of a recipe, failing on the first
/// that lacks the retry option.
fn apt_fetches_with_retries(dockerfile: &str, context: &str) -> Result<usize, String> {
    let commands = run_commands(&docker_instructions(dockerfile)?);
    let fetches: Vec<_> = commands
        .iter()
        .filter(|(_, command)| {
            command_name(command) == Some("apt-get")
                && (command_has(command, "update") || command_has(command, "install"))
        })
        .collect();
    for (_, command) in &fetches {
        if !command_has_pair(command, "-o", APT_RETRIES) {
            return Err(format!(
                "{context}: apt fetch lacks -o {APT_RETRIES}: {}",
                command.join(" ")
            ));
        }
    }
    Ok(fetches.len())
}

#[test]
fn image_recipes_retry_transient_apt_fetches() {
    let root = common::repo_root();
    for (path, fetches) in [
        ("Dockerfile", 8),
        ("crates/blr_sys/tools/Dockerfile.blr", 4),
        (".docker/Dockerfile.wheel", 2),
    ] {
        let Some(text) = read_docker_recipe(&root.join(path), path) else {
            return;
        };
        assert_eq!(apt_fetches_with_retries(&text, path), Ok(fetches));
    }
    let bare = "FROM scratch\nRUN apt-get update && apt-get install -y a=1\n";
    assert!(
        apt_fetches_with_retries(bare, "fixture")
            .is_err_and(|error| error.contains("apt fetch lacks -o Acquire::Retries=8")),
        "apt fetch retry policy must reject an install block without retries"
    );
}

#[test]
fn wheel_recipe_installs_no_unused_jq() {
    let root = common::repo_root();
    let Some(wheel_text) =
        read_docker_recipe(&root.join(".docker/Dockerfile.wheel"), "Dockerfile.wheel")
    else {
        return;
    };
    let commands =
        run_commands(&docker_instructions(&wheel_text).expect("wheel Dockerfile instructions"));
    let installs: Vec<_> = commands
        .iter()
        .filter(|(_, command)| {
            command_name(command) == Some("apt-get") && command_has(command, "install")
        })
        .collect();
    assert_eq!(
        installs.len(),
        1,
        "wheel recipe must have one apt package install"
    );
    // The crate publisher and the coverage summaries parse JSON with Python; nothing in the image
    // runs jq. Compare package names without their `:arch` and `=version` qualifiers.
    assert!(
        !installs[0].1.iter().any(|token| {
            let package = token.split('=').next().unwrap_or(token);
            package.split(':').next() == Some("jq")
        }),
        "wheel recipe must not install the unused jq"
    );
}

/// The root recipe, proven to satisfy the positive policy, as the base of rejection fixtures.
/// `None` when the Docker build context omits it.
fn accepted_root_recipe() -> Option<String> {
    let source = read_docker_recipe(&common::repo_root().join("Dockerfile"), "Dockerfile")?;
    docker_recipe_policy(&source, BlenderSourcePolicy::Required)
        .expect("fixture source must satisfy the positive policy");
    Some(source)
}

fn assert_recipe_rejected(fixture: &str, what: &str) {
    assert!(
        docker_recipe_policy(fixture, BlenderSourcePolicy::Required).is_err(),
        "{what} fixture must fail the Docker supply-chain policy"
    );
}

#[test]
fn docker_supply_chain_rejects_tag_only_from_fixture() {
    let Some(source) = accepted_root_recipe() else {
        return;
    };
    let fixture = source.replace(
        &format!("FROM --platform=linux/amd64 {UBUNTU_IMAGE} AS bpy-build"),
        "FROM ubuntu:26.10 AS bpy-build",
    );
    assert_recipe_rejected(&fixture, "tag-only FROM");
}

#[test]
fn docker_supply_chain_rejects_unversioned_apt_fixture() {
    let Some(source) = accepted_root_recipe() else {
        return;
    };
    assert_recipe_rejected(&source.replacen("gcc-14=", "gcc-14", 1), "unversioned apt");
}

#[test]
fn docker_supply_chain_rejects_missing_commit_or_hash_fixtures() {
    let Some(source) = accepted_root_recipe() else {
        return;
    };
    let fixtures = [
        (
            source.replace(
                &format!("test \"$(git rev-parse HEAD)\" = \"{BLENDER_COMMIT}\""),
                "test \"$(git rev-parse HEAD)\" = \"wrong\"",
            ),
            "missing Blender commit",
        ),
        (
            source.replace(RUSTUP_INIT_SHA256, "0"),
            "missing rustup hash",
        ),
        (
            source.replace(
                &format!(
                    "test \"$(git -C lib/linux_x64 rev-parse HEAD)\" = \"{BLENDER_LIB_COMMIT}\""
                ),
                "test \"$(git -C lib/linux_x64 rev-parse HEAD)\" = \"wrong\"",
            ),
            "missing Blender library commit",
        ),
        (
            source.replace("--objects --pointers", "--full"),
            "unsupported Git LFS --full",
        ),
    ];
    for (fixture, what) in &fixtures {
        assert_ne!(fixture, &source, "{what} fixture did not change the recipe");
        assert_recipe_rejected(fixture, what);
    }
}

#[test]
fn docker_supply_chain_rejects_reordered_blender_integrity_fixtures() {
    let root = common::repo_root();
    let Some(source) = read_docker_recipe(&root.join("Dockerfile"), "Dockerfile") else {
        return;
    };
    docker_recipe_policy(&source, BlenderSourcePolicy::Required)
        .expect("fixture source must satisfy the positive policy");

    let source_check = format!("RUN test \"$(git rev-parse HEAD)\" = \"{BLENDER_COMMIT}\"\n");
    assert!(
        source.contains(&source_check),
        "fixture source lost the expected Blender source check"
    );
    let source_before_clone = source.replacen(&source_check, "", 1).replacen(
        "RUN git clone --depth 1",
        &format!("{source_check}RUN git clone --depth 1"),
        1,
    );
    assert!(
        docker_recipe_policy(&source_before_clone, BlenderSourcePolicy::Required).is_err(),
        "source commit check before clone must fail the Docker supply-chain policy"
    );

    let update_block = format!(
        "RUN make update \\\n    && test \"$(git -C lib/linux_x64 rev-parse HEAD)\" = \"{BLENDER_LIB_COMMIT}\" \\\n    && (cd lib/linux_x64 && git lfs fsck --objects --pointers)"
    );
    assert!(
        source.contains(&update_block),
        "fixture source lost the expected Blender update block"
    );
    let lfs_before_update = format!(
        "RUN (cd lib/linux_x64 && git lfs fsck --objects --pointers)\nRUN make update \\\n    && test \"$(git -C lib/linux_x64 rev-parse HEAD)\" = \"{BLENDER_LIB_COMMIT}\""
    );
    let reordered_lfs = source.replace(&update_block, &lfs_before_update);
    assert!(
        docker_recipe_policy(&reordered_lfs, BlenderSourcePolicy::Required).is_err(),
        "Git LFS verification before make update must fail the Docker supply-chain policy"
    );
}

#[test]
fn docker_supply_chain_rejects_shell_decoys_and_unlocked_wrappers() {
    use std::fmt::Write as _;

    let root = common::repo_root();
    let Some(source) = read_docker_recipe(&root.join("Dockerfile"), "Dockerfile") else {
        return;
    };
    docker_recipe_policy(&source, BlenderSourcePolicy::Required)
        .expect("fixture source must satisfy the positive policy");

    let mut without_snapshot = source
        .lines()
        .filter(|line| !line.contains(APT_SNAPSHOT_PREFIX))
        .collect::<Vec<_>>()
        .join("\n");
    write!(
        without_snapshot,
        "\nRUN echo 'deb [{APT_KEYRING}] {APT_SNAPSHOT_PREFIX}{UBUNTU_SNAPSHOT} stonking main \
restricted universe multiverse'"
    )
    .expect("writing to a String cannot fail");
    assert!(
        docker_recipe_policy(&without_snapshot, BlenderSourcePolicy::Required).is_err(),
        "snapshot URL in an echo decoy must not satisfy the apt-source policy"
    );

    let wrapped_without_lock = source.replace(
        "RUN cargo test --locked --workspace --all-targets --all-features",
        "RUN /bin/bash -lc 'cargo test --workspace --all-targets --all-features'",
    );
    assert!(
        docker_recipe_policy(&wrapped_without_lock, BlenderSourcePolicy::Required).is_err(),
        "shell-wrapped Cargo without --locked must fail the policy"
    );
}

/// The root `Dockerfile`'s `bpy-build` stage documents itself as mirroring
/// `crates/blr_sys/tools/Dockerfile.blr` (and vice versa). Real consolidation is
/// rejected on purpose — each file must stay a standalone entrypoint — so this pins
/// the mirror instead: same base image, same gcc-14 compiler pins, and every build
/// package of the standalone toolchain present in the root stage.
#[test]
fn docker_toolchain_recipes_stay_in_sync() {
    let root = common::repo_root();
    let root_path = root.join("Dockerfile");
    let tool_path = root.join("crates/blr_sys/tools/Dockerfile.blr");
    let Some(root_text) = read_docker_recipe(&root_path, "Dockerfile") else {
        return;
    };
    let Some(tool_text) = read_docker_recipe(&tool_path, "Dockerfile.blr") else {
        return;
    };

    assert_eq!(
        base_image(&root_text, "Dockerfile"),
        base_image(&tool_text, "Dockerfile.blr"),
        "the bpy-build stage and Dockerfile.blr must share the same base image"
    );
    for pin in ["CC=gcc-14", "CXX=g++-14"] {
        assert!(root_text.contains(pin), "Dockerfile lost its `{pin}` pin");
        assert!(
            tool_text.contains(pin),
            "Dockerfile.blr lost its `{pin}` pin"
        );
    }

    // Anchor the scan at the bpy-build stage so a stage added earlier in the file
    // cannot silently repoint the comparison, and end it at the next stage so the runtime
    // stage's packages stay out of it. Every apt block is compared: the first one is only the
    // CA bootstrap, and the toolchain packages follow it.
    let bpy_build_at = root_text
        .find("AS bpy-build")
        .expect("Dockerfile must contain the `AS bpy-build` stage");
    let bpy_build = &root_text[bpy_build_at..];
    let bpy_build = bpy_build
        .find("\nFROM ")
        .map_or(bpy_build, |end| &bpy_build[..=end]);
    let root_blocks = apt_install_blocks(bpy_build, "Dockerfile (bpy-build stage)")
        .unwrap_or_else(|error| panic!("{error}"));
    let tool_blocks =
        apt_install_blocks(&tool_text, "Dockerfile.blr").unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(
        root_blocks, tool_blocks,
        "Dockerfile.blr and the root bpy-build stage must pin identical direct packages"
    );
    let root_packages: Vec<&String> = root_blocks.iter().flatten().collect();
    for package in tool_blocks.iter().flatten() {
        assert!(
            root_packages.contains(&package),
            "Dockerfile.blr package `{package}` is missing from the root Dockerfile's \
             bpy-build stage — the mirrored toolchain recipes drifted apart (see the \
             cross-reference headers in both files)"
        );
    }
}

/// SHA-256 of the DER `emSign ECC Root CA - G3` root. Ubuntu (`20260816ubuntu0.26.10.2`,
/// LP #2171507) and Debian (`20250419+deb13u1`) removed it after eight eMudhra intermediate keys
/// were compromised; certifi did so in 2026.10.18 (GHSA-6q48-6c7w-9gw2).
const EMSIGN_ECC_G3_SHA256: &str =
    "86a1ecba089c4a8d3bbe2734c612ba341d813e043cf9e8a862cd5c57a36bbe6b";
const EMSIGN_ECC_G3_SUBJECT: &str = "emSign ECC Root CA - G3";
const CA_BUNDLE: &str = "/etc/ssl/certs/ca-certificates.crt";

/// One build stage: its `AS` name, the image or stage it starts from, and its instructions.
struct DockerStage {
    name: Option<String>,
    base: String,
    instructions: Vec<DockerInstruction>,
}

fn docker_stages(dockerfile: &str) -> Result<Vec<DockerStage>, String> {
    let mut stages: Vec<DockerStage> = Vec::new();
    for instruction in docker_instructions(dockerfile)? {
        if instruction.keyword == "FROM" {
            let fields: Vec<&str> = instruction
                .body
                .split_whitespace()
                .filter(|field| !field.starts_with("--"))
                .collect();
            let name = match fields.as_slice() {
                [_] => None,
                [_, keyword, name] if keyword.eq_ignore_ascii_case("AS") => {
                    Some((*name).to_owned())
                }
                _ => return Err(format!("unexpected FROM form: {}", instruction.body)),
            };
            stages.push(DockerStage {
                name,
                base: fields[0].to_owned(),
                instructions: Vec::new(),
            });
        } else {
            stages
                .last_mut()
                .ok_or_else(|| format!("{} precedes the first FROM", instruction.keyword))?
                .instructions
                .push(instruction);
        }
    }
    if stages.is_empty() {
        return Err("recipe has no FROM line".into());
    }
    Ok(stages)
}

/// Index of the stage's `RUN` instruction that, under `set -e`, splits the CA bundle into its
/// certificates, fingerprints each DER encoding with `sha256sum`, proves that it examined every
/// certificate, and fails on the G3 fingerprint or subject.
fn distrusted_root_check(commands: &[(usize, Vec<String>)]) -> Option<usize> {
    let token_has = |command: &[String], parts: &[&str]| {
        command
            .iter()
            .any(|token| parts.iter().all(|part| token.contains(part)))
    };
    commands
        .iter()
        .filter(|(_, command)| {
            command_name(command) == Some("csplit") && command_has(command, CA_BUNDLE)
        })
        .map(|(index, _)| *index)
        .find(|index| {
            let run: Vec<&[String]> = commands
                .iter()
                .filter(|(instruction, _)| instruction == index)
                .map(|(_, command)| command.as_slice())
                .collect();
            let fail_fast = run.iter().any(|command| {
                command_name(command) == Some("set")
                    && command[1..]
                        .iter()
                        .any(|flag| flag.starts_with('-') && flag.contains('e'))
            });
            let fingerprinted = run
                .iter()
                .any(|command| token_has(command, &["openssl x509", "-outform DER | sha256sum"]));
            let counted = run.iter().any(|command| {
                command_name(command) == Some("test")
                    && command_has(command, "-eq")
                    && token_has(command, &["wc -l"])
                    && token_has(
                        command,
                        &["grep -c", "-----BEGIN CERTIFICATE-----", CA_BUNDLE],
                    )
            });
            let rejected = run.iter().any(|command| {
                command_name(command) == Some("test")
                    && command_has_pair(command, "-eq", "0")
                    && token_has(
                        command,
                        &["grep -c", EMSIGN_ECC_G3_SHA256, EMSIGN_ECC_G3_SUBJECT],
                    )
            });
            fail_fast && fingerprinted && counted && rejected
        })
}

/// Every stage that installs `ca-certificates` must reject the distrusted root after its last
/// install; every other stage must start from a stage that does, so each final image is covered.
fn distrusted_root_policy(dockerfile: &str) -> Result<(), String> {
    let stages = docker_stages(dockerfile)?;
    let mut checked: Vec<&str> = Vec::new();
    for (position, stage) in stages.iter().enumerate() {
        let commands = run_commands(&stage.instructions);
        let installed = commands
            .iter()
            .filter(|(_, command)| {
                command_has(command, "apt-get")
                    && command_has(command, "install")
                    && command
                        .iter()
                        .any(|token| token.starts_with("ca-certificates="))
            })
            .map(|(index, _)| *index)
            .max();
        let covered = match installed {
            Some(installed) => {
                distrusted_root_check(&commands).is_some_and(|check| check > installed)
            }
            None => checked.contains(&stage.base.as_str()),
        };
        if !covered {
            let label = stage.name.as_deref().unwrap_or("unnamed");
            return Err(format!(
                "stage {position} ({label}) neither rejects {EMSIGN_ECC_G3_SUBJECT} in \
                 {CA_BUNDLE} after its last ca-certificates install nor starts from a stage \
                 that does"
            ));
        }
        if let Some(name) = &stage.name {
            checked.push(name);
        }
    }
    Ok(())
}

/// Each image's trust store, and the stage its final image derives from, must fail the
/// build while it still carries the compromised emSign root.
#[test]
fn docker_images_reject_the_distrusted_emsign_root() {
    let root = common::repo_root();
    for (path, context) in [
        ("Dockerfile", "Dockerfile"),
        ("crates/blr_sys/tools/Dockerfile.blr", "Dockerfile.blr"),
        (".docker/Dockerfile.wheel", "Dockerfile.wheel"),
    ] {
        let Some(text) = read_docker_recipe(&root.join(path), context) else {
            continue;
        };
        distrusted_root_policy(&text).unwrap_or_else(|error| panic!("{context}: {error}"));

        let check_start = text
            .find("# The trust store must not carry")
            .unwrap_or_else(|| panic!("{context}: fixture lost the check comment"));
        let check_end = text[check_start..]
            .find("    rm -rf \"${certs}\"\n")
            .map_or_else(
                || panic!("{context}: fixture lost the check RUN"),
                |end| check_start + end + "    rm -rf \"${certs}\"\n".len(),
            );
        let fixtures = [
            (
                format!("{}{}", &text[..check_start], &text[check_end..]),
                "without its first check",
            ),
            (
                text.replace(EMSIGN_ECC_G3_SHA256, &"0".repeat(64)),
                "with another fingerprint",
            ),
            (
                text.replace("-eq \"$(grep -c -x", "-ge \"$(grep -c -x"),
                "without proof that every certificate was examined",
            ),
            (
                format!("{text}RUN apt-get install -y --no-install-recommends ca-certificates=0\n"),
                "with a later ca-certificates install",
            ),
        ];
        for (fixture, description) in fixtures {
            assert_ne!(
                fixture, text,
                "{context}: fixture {description} is unchanged"
            );
            assert!(
                distrusted_root_policy(&fixture).is_err(),
                "{context}: the recipe {description} must fail the distrusted-root policy"
            );
        }
    }
}

/// Index of the stage's `RUN` instruction that, under `set -e`, finds every
/// `certifi/cacert.pem`, proves it found one, overwrites each with the system bundle and
/// compares the bytes afterwards.
fn python_ca_bundle_replacement(commands: &[(usize, Vec<String>)]) -> Option<usize> {
    commands
        .iter()
        .filter(|(_, command)| {
            command
                .iter()
                .any(|token| token.contains("find ") && token.contains("*/certifi/cacert.pem"))
        })
        .map(|(index, _)| *index)
        .find(|index| {
            let run: Vec<&[String]> = commands
                .iter()
                .filter(|(instruction, _)| instruction == index)
                .map(|(_, command)| command.as_slice())
                .collect();
            let fail_fast = run.iter().any(|command| {
                command_name(command) == Some("set")
                    && command[1..]
                        .iter()
                        .any(|flag| flag.starts_with('-') && flag.contains('e'))
            });
            let found = run
                .iter()
                .any(|command| command_name(command) == Some("test") && command_has(command, "-n"));
            let replaced = run
                .iter()
                .any(|command| command_has(command, "install") && command_has(command, CA_BUNDLE));
            let compared = run.iter().any(|command| {
                command_name(command) == Some("cmp") && command_has(command, CA_BUNDLE)
            });
            fail_fast && found && replaced && compared
        })
}

/// Every stage that starts from a Python image, copies in a Python tree or installs into one
/// must replace its certifi bundles with the checked system bundle after the last such step.
fn python_ca_bundle_policy(dockerfile: &str) -> Result<(), String> {
    for (position, stage) in docker_stages(dockerfile)?.iter().enumerate() {
        let provider = stage
            .instructions
            .iter()
            .enumerate()
            .filter(|(_, instruction)| {
                (instruction.keyword == "COPY"
                    && instruction
                        .body
                        .split_whitespace()
                        .any(|field| field.ends_with("/python")))
                    || (instruction.keyword == "RUN"
                        && (instruction.body.contains("pip install")
                            || instruction.body.contains("-m venv")))
            })
            .map(|(index, _)| index)
            .max();
        if provider.is_none() && !stage.base.starts_with("python:") {
            continue;
        }
        let replacement = python_ca_bundle_replacement(&run_commands(&stage.instructions));
        let covered =
            replacement.is_some_and(|replacement| provider.is_none_or(|last| replacement > last));
        if !covered {
            let label = stage.name.as_deref().unwrap_or("unnamed");
            return Err(format!(
                "stage {position} ({label}) provides Python but does not replace its certifi \
                 bundles with {CA_BUNDLE} afterwards"
            ));
        }
    }
    Ok(())
}

/// The Python trust stores in each image, Blender's bundled certifi and pip's vendored
/// copies included, must be the checked system bundle rather than one that still trusts the
/// compromised emSign root.
#[test]
fn docker_images_replace_python_ca_bundles() {
    let root = common::repo_root();
    for (path, context, covered) in [
        ("Dockerfile", "Dockerfile", true),
        (
            "crates/blr_sys/tools/Dockerfile.blr",
            "Dockerfile.blr",
            false,
        ),
        (".docker/Dockerfile.wheel", "Dockerfile.wheel", true),
    ] {
        let Some(text) = read_docker_recipe(&root.join(path), context) else {
            continue;
        };
        python_ca_bundle_policy(&text).unwrap_or_else(|error| panic!("{context}: {error}"));
        if !covered {
            continue;
        }
        let start = text
            .find("# Python's certifi bundles")
            .unwrap_or_else(|| panic!("{context}: fixture lost the replacement comment"));
        let end = text[start..].find("    done\n").map_or_else(
            || panic!("{context}: fixture lost the replacement RUN"),
            |end| start + end + "    done\n".len(),
        );
        let fixtures = [
            (
                format!("{}{}", &text[..start], &text[end..]),
                "without the replacement",
            ),
            (
                text.replacen("    test -n \"${bundles}\"; \\\n", "", 1),
                "without proof that a bundle was found",
            ),
            (
                text.replacen(
                    "      cmp -s /etc/ssl/certs/ca-certificates.crt \"${bundle}\"; \\\n",
                    "",
                    1,
                ),
                "without the byte comparison",
            ),
            (
                format!("{text}RUN python3 -m pip install --no-cache-dir example==1\n"),
                "with a later pip install",
            ),
        ];
        for (fixture, description) in fixtures {
            assert_ne!(
                fixture, text,
                "{context}: fixture {description} is unchanged"
            );
            assert!(
                python_ca_bundle_policy(&fixture).is_err(),
                "{context}: the recipe {description} must fail the Python CA bundle policy"
            );
        }
    }
}

/// Both images install only their MSRV compiler, and the two development containers
/// that mount the repository pin it through `RUSTUP_TOOLCHAIN`, which outranks the mounted
/// `rust-toolchain.toml`; without the pin rustup would download the CI stable compiler.
#[cfg(unix)]
#[test]
fn development_containers_pin_the_image_compiler() {
    let root = common::repo_root();
    let Some(dockerfile) = read_docker_recipe(&root.join("Dockerfile"), "Dockerfile") else {
        return;
    };
    let Some(wheel) =
        read_docker_recipe(&root.join(".docker/Dockerfile.wheel"), "Dockerfile.wheel")
    else {
        return;
    };
    let Some(dev) = read_docker_recipe(&root.join(".docker/dev.bash"), "dev.bash") else {
        return;
    };
    let Some(devcontainer) = read_docker_recipe(
        &root.join(".devcontainer/devcontainer.json"),
        "devcontainer.json",
    ) else {
        return;
    };
    let image = dockerfile
        .split("--default-toolchain \"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("Dockerfile rustup --default-toolchain");
    assert!(
        wheel.contains(&format!("\"--default-toolchain\", \"{image}\"")),
        "Dockerfile.wheel installs a different default toolchain than Dockerfile ({image})"
    );
    assert!(
        dev.contains(&format!("    -e \"RUSTUP_TOOLCHAIN={image}\" \\\n")),
        "dev.bash must pin RUSTUP_TOOLCHAIN to the image compiler {image}"
    );
    assert!(
        devcontainer.contains(&format!("\"RUSTUP_TOOLCHAIN\": \"{image}\"")),
        "devcontainer.json must pin RUSTUP_TOOLCHAIN to the image compiler {image}"
    );
}

/// The standalone generator instructions must not turn the host's whole workspace or
/// `external/` tree into a Docker bind. `make bpy` needs the checkout and its sibling build
/// cache, while the dumper only needs the built `bin` tree; each is mounted explicitly.
#[test]
fn generator_readme_uses_narrow_host_mounts() {
    let root = common::repo_root();
    let readme = root.join("crates/blr_sys/tools/README.md");
    let text = fs::read_to_string(&readme)
        .unwrap_or_else(|error| panic!("failed to read {}: {error}", readme.display()));

    for checkout_root in [
        r#"BLR="$(git rev-parse --show-toplevel)""#,
        r#"WS="$(cd "$BLR/.." && pwd)""#,
        r#"( cd "$BLR/crates/blr_sys" && docker build -t blr-bpy-builder -f tools/Dockerfile.blr . )"#,
    ] {
        assert!(
            text.contains(checkout_root),
            "generator README must derive its checkout root without assuming a directory name: {checkout_root:?}"
        );
    }

    for broad_mount in [
        r#"--mount type=bind,src="$WS",dst=/work"#,
        r#"--mount type=bind,src="$WS/external",dst=/work/external"#,
        r#"-v "$WS:/work""#,
        r#"--mount type=bind,src="$BLR",dst=/work"#,
        r#"-v "$BLR:/work""#,
    ] {
        assert!(
            !text.contains(broad_mount),
            "generator README contains broad host bind {broad_mount:?}"
        );
    }

    for required in [
        r#"--user "$(id -u):$(id -g)""#,
        r#"--mount type=bind,src="$WS/external/blender-v5.3",dst=/work/blender-v5.3"#,
        r#"--mount type=bind,src="$WS/external/build_linux_bpy",dst=/work/build_linux_bpy"#,
        r#"--mount type=bind,src="$BLR/crates/blr_sys/tools/dump_rna.py",dst=/work/dump_rna.py,readonly"#,
        r#"--mount type=bind,src="$WS/external/blender-v5.3",dst=/work/blender-v5.3,readonly"#,
        r#"--mount type=bind,src="$WS/external/build_linux_bpy/bin",dst=/work/bpy-bin,readonly"#,
        r#"--mount type=bind,src="$schema_output",dst=/work/output"#,
        "`.dockerignore`",
    ] {
        assert!(
            text.contains(required),
            "generator README lost required narrow-mount/permission guidance {required:?}"
        );
    }
}
