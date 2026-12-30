//! The consumer workspace: its manifest, members, what Cargo checks in it, and configuration files.

use crate::protocol;
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Debug, Clone, Deserialize)]
pub struct Package {
    pub id: String,
    pub name: String,
    pub manifest_path: PathBuf,
    #[serde(default)]
    pub rust_version: Option<String>,
}

impl Package {
    pub fn dir(&self) -> &Path {
        self.manifest_path.parent().unwrap_or(Path::new("."))
    }
}

#[derive(Debug, Deserialize)]
struct Metadata {
    packages: Vec<Package>,
    workspace_members: Vec<String>,
    workspace_root: PathBuf,
}

/// The configuration that applies to one member.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberConfig {
    pub path: PathBuf,
    pub sha256: String,
    /// Whether it turns on cross-crate summaries.
    pub summaries: bool,
}

#[derive(Debug)]
pub struct Workspace {
    /// The manifest every step uses.
    pub manifest: PathBuf,
    pub root: PathBuf,
    /// Workspace members by package id.
    pub members: BTreeMap<String, Package>,
}

/// A unit Cargo plans to check because it was selected, not because another unit needs it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Root {
    pub package_id: String,
    pub target: String,
    /// The target's kinds, joined with `,` as in Cargo's messages.
    pub kind: String,
}

/// What `cargo check` will check for a selection, as Cargo itself computed it.
#[derive(Debug)]
pub struct Plan {
    /// The packages of the roots, by id: the ones Dylint analyzes. Cargo sets
    /// `CARGO_PRIMARY_PACKAGE` for every unit of these packages and for no other.
    pub scope: Vec<String>,
    pub roots: Vec<Root>,
}

#[derive(Deserialize)]
struct UnitGraph {
    version: u32,
    units: Vec<GraphUnit>,
    roots: Vec<usize>,
}

#[derive(Deserialize)]
struct GraphUnit {
    pkg_id: String,
    target: GraphTarget,
}

#[derive(Deserialize)]
struct GraphTarget {
    name: String,
    kind: Vec<String>,
}

/// How to run `cargo` for workspace queries: through the pinned toolchain when it is installed,
/// so a consumer's own toolchain pin or an outer `cargo +stable` doesn't matter.
pub struct CargoTool<'a> {
    pub toolchain: Option<&'a str>,
}

impl CargoTool<'_> {
    pub fn command(&self) -> Command {
        let mut command = Command::new("cargo");
        // `cargo async-vet` runs with `CARGO` set to the outer Cargo, which may be another
        // toolchain's. Dylint removes `RUSTC` too.
        command.env_remove("CARGO").env_remove("RUSTC");
        // Through rustup's proxy, a query would otherwise install a missing toolchain that the
        // consumer's `rust-toolchain.toml` names.
        command.env("RUSTUP_AUTO_INSTALL", "0");
        if let Some(toolchain) = self.toolchain {
            command.env("RUSTUP_TOOLCHAIN", toolchain);
        }
        command
    }
}

impl Workspace {
    pub fn load(
        manifest_path: Option<&Path>,
        cargo: &CargoTool<'_>,
        offline: bool,
    ) -> Result<Self> {
        let manifest = match manifest_path {
            Some(path) => {
                let path = std::path::absolute(path)
                    .with_context(|| format!("resolve `{}`", path.display()))?;
                if !path.is_file() {
                    bail!("manifest `{}` does not exist", path.display());
                }
                path
            }
            None => locate_project(cargo)?,
        };

        let mut command = cargo.command();
        command.args([
            "metadata",
            "--format-version",
            "1",
            "--no-deps",
            "--manifest-path",
        ]);
        command.arg(&manifest);
        if offline {
            command.arg("--offline");
        }
        let output = command.output().context("run `cargo metadata`")?;
        if !output.status.success() {
            bail!(
                "`cargo metadata` failed for `{}`:\n{}",
                manifest.display(),
                String::from_utf8_lossy(&output.stderr).trim_end()
            );
        }
        let metadata: Metadata =
            serde_json::from_slice(&output.stdout).context("read `cargo metadata` output")?;

        let mut members = BTreeMap::new();
        for package in metadata.packages {
            if metadata.workspace_members.contains(&package.id) {
                members.insert(package.id.clone(), package);
            }
        }
        Ok(Self {
            manifest,
            root: metadata.workspace_root,
            members,
        })
    }

    /// Asks Cargo what `cargo check` with `args` checks, so package and target selection mean
    /// exactly what they mean to Cargo. `args` must be the selection the check passes, and
    /// `driver` the wrapper Dylint sets, so Cargo plans with the compiler the check uses.
    pub fn plan(&self, cargo: &CargoTool<'_>, args: &[String], driver: &Path) -> Result<Plan> {
        let output = cargo
            .command()
            .env("RUSTC_WORKSPACE_WRAPPER", driver)
            .args([
                "check",
                "--unit-graph",
                "-Z",
                "unstable-options",
                "--manifest-path",
            ])
            .arg(&self.manifest)
            .args(args)
            .output()
            .context("run `cargo check --unit-graph`")?;
        // Its warnings, such as for an `--exclude` that matches nothing, come again from the
        // check itself.
        if !output.status.success() {
            bail!(
                "Cargo can't check this selection:\n{}",
                String::from_utf8_lossy(&output.stderr).trim_end()
            );
        }
        self.read_plan(&output.stdout)
    }

    fn read_plan(&self, json: &[u8]) -> Result<Plan> {
        let graph: UnitGraph = serde_json::from_slice(json).context("read Cargo's unit graph")?;
        if graph.version != 1 {
            bail!(
                "Cargo's unit graph has version {}, which this version doesn't read",
                graph.version
            );
        }
        let mut roots = Vec::new();
        for &index in &graph.roots {
            let unit = graph.units.get(index).with_context(|| {
                format!("Cargo's unit graph names a root unit {index} it doesn't have")
            })?;
            roots.push(Root {
                package_id: unit.pkg_id.clone(),
                target: unit.target.name.clone(),
                kind: unit.target.kind.join(","),
            });
        }
        roots.sort();
        let mut scope = roots
            .iter()
            .map(|root| root.package_id.clone())
            .collect::<Vec<_>>();
        scope.dedup();
        // Dylint's driver wraps only workspace members, so another package would report nothing.
        let outside = scope
            .iter()
            .filter(|id| !self.members.contains_key(*id))
            .map(String::as_str)
            .collect::<Vec<_>>();
        if !outside.is_empty() {
            bail!(
                "`{}` is not a member of the workspace at `{}`; async-vet checks workspace \
                 members only",
                outside.join("`, `"),
                self.root.display()
            );
        }
        if scope.is_empty() {
            bail!(
                "Cargo checks no target for this selection; check the target and feature \
                 selection, such as `required-features`"
            );
        }
        Ok(Plan { scope, roots })
    }

    /// The configuration of each member, found the way the lint finds it.
    /// The configuration that applies to each of `ids`, all members by default. A check reads only
    /// the selected members', so a broken file elsewhere doesn't fail it.
    pub fn configs(
        &self,
        ids: Option<&[String]>,
    ) -> Result<BTreeMap<String, Option<MemberConfig>>> {
        let mut configs = BTreeMap::new();
        for (id, package) in &self.members {
            if ids.is_some_and(|ids| !ids.contains(id)) {
                continue;
            }
            let config = match protocol::find_config(package.dir()) {
                Some(path) => {
                    let bytes = std::fs::read(&path)
                        .with_context(|| format!("read `{}`", path.display()))?;
                    Some(MemberConfig {
                        summaries: summaries_enabled(&bytes),
                        path,
                        sha256: protocol::sha256_hex(&bytes),
                    })
                }
                None => None,
            };
            configs.insert(id.clone(), config);
        }
        Ok(configs)
    }

    /// A short value that changes when the configuration file of a member in `configs` is added,
    /// removed, moved or edited. Passed to rustc as a cfg, so Cargo re-checks instead of replaying old results.
    pub fn config_digest(&self, configs: &BTreeMap<String, Option<MemberConfig>>) -> String {
        let mut hasher = Sha256::new();
        hasher.update(b"async-vet-config-v1");
        for (id, config) in configs {
            hasher.update(id.as_bytes());
            hasher.update([0]);
            match config {
                Some(config) => {
                    hasher.update(self.relative(&config.path).as_bytes());
                    hasher.update([0]);
                    hasher.update(config.sha256.as_bytes());
                }
                None => hasher.update(b"none"),
            }
            hasher.update([0]);
        }
        hasher.finalize()[..8]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    /// A short value naming the packages in a plan's scope. Cargo doesn't re-run a member that was
    /// compiled only as a dependency (and so not analyzed) when it becomes part of the scope, so
    /// the scope is passed to rustc as a cfg too.
    pub fn scope_digest(scope: &[String]) -> String {
        let mut hasher = Sha256::new();
        hasher.update(b"async-vet-scope-v1");
        for id in scope {
            hasher.update(id.as_bytes());
            hasher.update([0]);
        }
        hasher.finalize()[..8]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    /// `path` relative to the workspace root, with `/` separators, or as given if it is outside.
    pub fn relative(&self, path: &Path) -> String {
        let relative = path.strip_prefix(&self.root).unwrap_or(path);
        relative
            .components()
            .map(|component| component.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/")
    }
}

#[cfg(test)]
impl Workspace {
    /// A workspace at `root` with members `(id, name, manifest)`.
    pub fn for_tests(root: &str, members: &[(&str, &str, &str)]) -> Self {
        Self {
            manifest: PathBuf::from(root).join("Cargo.toml"),
            root: PathBuf::from(root),
            members: members
                .iter()
                .map(|(id, name, manifest)| {
                    (
                        id.to_string(),
                        Package {
                            id: id.to_string(),
                            name: name.to_string(),
                            manifest_path: PathBuf::from(manifest),
                            rust_version: None,
                        },
                    )
                })
                .collect(),
        }
    }
}

/// The lint's reading of `summaries`: a boolean, or one of its accepted words. An unreadable file
/// is reported by the lint itself.
fn summaries_enabled(bytes: &[u8]) -> bool {
    let Some(value) = std::str::from_utf8(bytes)
        .ok()
        .and_then(|text| toml::from_str::<toml::Table>(text).ok())
        .and_then(|table| table.get("summaries").cloned())
    else {
        return false;
    };
    match value {
        toml::Value::Boolean(enabled) => enabled,
        toml::Value::String(word) => protocol::summaries_word(&word).unwrap_or(false),
        _ => false,
    }
}

fn locate_project(cargo: &CargoTool<'_>) -> Result<PathBuf> {
    let output = cargo
        .command()
        .args(["locate-project", "--message-format", "plain"])
        .output()
        .context("run `cargo locate-project`")?;
    if !output.status.success() {
        // Cargo's message says why, such as that there is no `Cargo.toml`, or that the toolchain
        // the directory pins isn't installed.
        bail!(
            "`cargo locate-project` failed: {}",
            String::from_utf8_lossy(&output.stderr).trim_end()
        );
    }
    Ok(PathBuf::from(
        String::from_utf8_lossy(&output.stdout).trim_end(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summaries_are_read_like_the_lint_reads_them() {
        assert!(summaries_enabled(b"summaries = true"));
        assert!(summaries_enabled(b"summaries = \"Export\""));
        assert!(!summaries_enabled(b"summaries = \"off\""));
        assert!(!summaries_enabled(b"blocking_functions = []"));
        assert!(!summaries_enabled(b"not toml ["));
    }

    fn graph(units: &[(&str, &str, &str)], roots: &[usize]) -> Vec<u8> {
        let units = units
            .iter()
            .map(|(id, name, kind)| {
                serde_json::json!({
                    "pkg_id": id,
                    "target": {"name": name, "kind": [kind]},
                    "mode": "check",
                    "dependencies": [],
                })
            })
            .collect::<Vec<_>>();
        serde_json::to_vec(&serde_json::json!({"version": 1, "units": units, "roots": roots}))
            .unwrap()
    }

    #[test]
    fn the_scope_is_the_packages_of_the_roots() {
        let workspace = Workspace::for_tests(
            "/w",
            &[
                (
                    "path+file:///w/server#0.1.0",
                    "server",
                    "/w/server/Cargo.toml",
                ),
                (
                    "path+file:///w/helper#0.1.0",
                    "helper",
                    "/w/helper/Cargo.toml",
                ),
            ],
        );
        // `--workspace --bins`: `helper` is compiled for `server`, but isn't a root.
        let plan = workspace
            .read_plan(&graph(
                &[
                    ("path+file:///w/server#0.1.0", "server", "bin"),
                    ("path+file:///w/server#0.1.0", "server", "lib"),
                    ("path+file:///w/helper#0.1.0", "helper", "lib"),
                ],
                &[0],
            ))
            .unwrap();
        assert_eq!(plan.scope, ["path+file:///w/server#0.1.0"]);
        assert_eq!(plan.roots.len(), 1);
        assert_eq!(plan.roots[0].kind, "bin");

        // A dependency can be a root, as with `-p serde`, but Dylint doesn't lint it.
        let error = workspace
            .read_plan(&graph(
                &[("registry+https://example#serde@1.0.0", "serde", "lib")],
                &[0],
            ))
            .unwrap_err();
        assert!(
            error.to_string().contains("workspace members only"),
            "{error}"
        );

        assert!(workspace.read_plan(&graph(&[], &[])).is_err());
        assert!(workspace.read_plan(&graph(&[], &[3])).is_err());
    }
}
