//! `KiCad` IPC, process, and JSON adapter for read-only DRC validation.

use std::ffi::OsString;
use std::fmt::Display;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use kicad_autoflow::drc::{
    DrcAffectedItem, DrcCategory, DrcFinding, DrcPosition, DrcReport, DrcSeverity, IgnoredDrcCheck,
};
use kicad_ipc_rs::{DocumentType, KiCadClient, KiCadError};
use serde_json::{Map, Value};

const DRC_VIOLATIONS_EXIT_CODE: i32 = 5;
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// Failure to create or inspect a temporary `KiCad` DRC copy.
#[derive(Debug)]
pub enum DrcError {
    KiCad(KiCadError),
    Io {
        operation: &'static str,
        source: io::Error,
    },
    Json(serde_json::Error),
    InvalidReport(String),
    AmbiguousBoardDocuments(usize),
    EmptyBinaryPath,
    NonUnicodePath(PathBuf),
    CliFailed {
        exit_code: Option<i32>,
        output: String,
    },
}

impl Display for DrcError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::KiCad(error) => write!(formatter, "KiCad IPC error: {error}"),
            Self::Io { operation, source } => write!(formatter, "{operation}: {source}"),
            Self::Json(error) => write!(formatter, "invalid KiCad DRC JSON: {error}"),
            Self::InvalidReport(message) => {
                write!(formatter, "invalid KiCad DRC report: {message}")
            }
            Self::AmbiguousBoardDocuments(count) => write!(
                formatter,
                "expected exactly one open PCB document, found {count}"
            ),
            Self::EmptyBinaryPath => write!(formatter, "KiCad returned an empty kicad-cli path"),
            Self::NonUnicodePath(path) => {
                write!(formatter, "path is not valid Unicode: {}", path.display())
            }
            Self::CliFailed { exit_code, output } => write!(
                formatter,
                "kicad-cli DRC failed with exit code {}: {output}",
                exit_code.map_or_else(|| "signal".to_string(), |code| code.to_string())
            ),
        }
    }
}

impl std::error::Error for DrcError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::KiCad(error) => Some(error),
            Self::Io { source, .. } => Some(source),
            Self::Json(error) => Some(error),
            Self::InvalidReport(_)
            | Self::AmbiguousBoardDocuments(_)
            | Self::EmptyBinaryPath
            | Self::NonUnicodePath(_)
            | Self::CliFailed { .. } => None,
        }
    }
}

impl From<KiCadError> for DrcError {
    fn from(error: KiCadError) -> Self {
        Self::KiCad(error)
    }
}

impl From<serde_json::Error> for DrcError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

/// Saves the active board to an isolated workspace and runs `KiCad`'s own DRC engine.
///
/// The open document is never saved or mutated. Zone refill, the DRC report, and any
/// project copy created by `KiCad` exist only in the temporary workspace.
pub async fn run_current_board_drc(client: &KiCadClient) -> Result<DrcReport, DrcError> {
    run_current_board_drc_with_items(client, "").await
}

/// Saves the active board, inserts candidate items only in the isolated copy, and runs DRC.
pub async fn run_current_board_drc_with_items(
    client: &KiCadClient,
    board_items: &str,
) -> Result<DrcReport, DrcError> {
    let documents = client.get_open_documents(DocumentType::Pcb).await?;
    let [document] = documents.as_slice() else {
        return Err(DrcError::AmbiguousBoardDocuments(documents.len()));
    };

    let cli_path = client.get_kicad_binary_path("kicad-cli").await?;
    if cli_path.trim().is_empty() {
        return Err(DrcError::EmptyBinaryPath);
    }

    let workspace = TemporaryWorkspace::create()?;
    let board_path = workspace
        .path()
        .join(temporary_board_name(document.board_filename.as_deref()));
    let report_path = workspace.path().join("autoflow-drc.json");
    client
        .save_copy_of_document(path_string(&board_path)?, false, true)
        .await?;
    if !board_items.is_empty() {
        insert_board_items(&board_path, board_items)?;
    }

    let output = Command::new(cli_path)
        .args(drc_arguments(&board_path, &report_path))
        .output()
        .map_err(|source| DrcError::Io {
            operation: "failed to execute kicad-cli",
            source,
        })?;

    validate_cli_status(output.status, &output.stdout, &output.stderr)?;
    let bytes = fs::read(&report_path).map_err(|source| DrcError::Io {
        operation: "failed to read the KiCad DRC report",
        source,
    })?;
    parse_drc_report(&bytes)
}

fn insert_board_items(board_path: &Path, board_items: &str) -> Result<(), DrcError> {
    let mut board = fs::read_to_string(board_path).map_err(|source| DrcError::Io {
        operation: "failed to read temporary KiCad board",
        source,
    })?;
    let Some(final_close) = board.rfind(')') else {
        return Err(DrcError::InvalidReport(
            "temporary KiCad board has no closing expression".to_string(),
        ));
    };
    board.insert_str(final_close, board_items);
    fs::write(board_path, board).map_err(|source| DrcError::Io {
        operation: "failed to write routing candidate to temporary KiCad board",
        source,
    })
}

fn drc_arguments(board_path: &Path, report_path: &Path) -> Vec<OsString> {
    [
        OsString::from("pcb"),
        OsString::from("drc"),
        OsString::from("--format"),
        OsString::from("json"),
        OsString::from("--units"),
        OsString::from("mm"),
        OsString::from("--severity-all"),
        OsString::from("--exit-code-violations"),
        OsString::from("--refill-zones"),
        OsString::from("--output"),
        report_path.as_os_str().to_owned(),
        board_path.as_os_str().to_owned(),
    ]
    .into_iter()
    .collect()
}

fn validate_cli_status(status: ExitStatus, stdout: &[u8], stderr: &[u8]) -> Result<(), DrcError> {
    if status.success() || is_drc_result_exit_code(status.code()) {
        return Ok(());
    }

    let combined = format!(
        "stdout: {}; stderr: {}",
        bounded_output(stdout),
        bounded_output(stderr)
    );
    Err(DrcError::CliFailed {
        exit_code: status.code(),
        output: combined,
    })
}

fn is_drc_result_exit_code(exit_code: Option<i32>) -> bool {
    exit_code == Some(DRC_VIOLATIONS_EXIT_CODE)
}

fn bounded_output(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let mut bounded = text.chars().take(2_000).collect::<String>();
    if text.chars().count() > 2_000 {
        bounded.push_str("...");
    }
    bounded.trim().to_string()
}

fn temporary_board_name(board_filename: Option<&str>) -> OsString {
    board_filename
        .map(Path::new)
        .and_then(Path::file_name)
        .filter(|name| {
            Path::new(name)
                .extension()
                .is_some_and(|extension| extension == "kicad_pcb")
        })
        .map_or_else(
            || OsString::from("autoflow-drc.kicad_pcb"),
            std::ffi::OsStr::to_owned,
        )
}

fn path_string(path: &Path) -> Result<String, DrcError> {
    path.to_str()
        .map(ToOwned::to_owned)
        .ok_or_else(|| DrcError::NonUnicodePath(path.to_path_buf()))
}

fn parse_drc_report(bytes: &[u8]) -> Result<DrcReport, DrcError> {
    let root: Value = serde_json::from_slice(bytes)?;
    let object = as_object(&root, "report root")?;
    let kicad_version = required_string(object, "kicad_version", "report root")?;
    let coordinate_units = required_string(object, "coordinate_units", "report root")?;

    let mut findings = Vec::new();
    append_findings(object, "violations", DrcCategory::Violation, &mut findings)?;
    append_findings(
        object,
        "unconnected_items",
        DrcCategory::Unconnected,
        &mut findings,
    )?;
    append_findings(
        object,
        "schematic_parity",
        DrcCategory::SchematicParity,
        &mut findings,
    )?;

    let ignored_checks = object
        .get("ignored_checks")
        .map_or_else(|| Ok(Vec::new()), parse_ignored_checks)?;

    Ok(DrcReport::new(
        kicad_version,
        coordinate_units,
        findings,
        ignored_checks,
    ))
}

fn append_findings(
    object: &Map<String, Value>,
    key: &str,
    category: DrcCategory,
    findings: &mut Vec<DrcFinding>,
) -> Result<(), DrcError> {
    let values = required_array(object, key, "report root")?;
    for (index, value) in values.iter().enumerate() {
        let context = format!("{key}[{index}]");
        findings.push(parse_finding(value, category, &context)?);
    }
    Ok(())
}

fn parse_finding(
    value: &Value,
    category: DrcCategory,
    context: &str,
) -> Result<DrcFinding, DrcError> {
    let object = as_object(value, context)?;
    let severity = match required_string(object, "severity", context)?.as_str() {
        "error" => DrcSeverity::Error,
        "warning" => DrcSeverity::Warning,
        other => {
            return Err(DrcError::InvalidReport(format!(
                "{context}.severity has unsupported value {other:?}"
            )));
        }
    };
    let items = required_array(object, "items", context)?
        .iter()
        .enumerate()
        .map(|(index, item)| parse_affected_item(item, &format!("{context}.items[{index}]")))
        .collect::<Result<Vec<_>, _>>()?;

    Ok(DrcFinding {
        category,
        finding_type: required_string(object, "type", context)?,
        description: required_string(object, "description", context)?,
        severity,
        excluded: optional_bool(object, "excluded", context)?.unwrap_or(false),
        exclusion_comment: optional_string(object, "comment", context)?,
        items,
    })
}

fn parse_affected_item(value: &Value, context: &str) -> Result<DrcAffectedItem, DrcError> {
    let object = as_object(value, context)?;
    let position_value = object
        .get("pos")
        .ok_or_else(|| missing_field(context, "pos"))?;
    let position = as_object(position_value, &format!("{context}.pos"))?;
    Ok(DrcAffectedItem {
        uuid: required_string(object, "uuid", context)?,
        description: required_string(object, "description", context)?,
        position: DrcPosition {
            x: required_number(position, "x", &format!("{context}.pos"))?,
            y: required_number(position, "y", &format!("{context}.pos"))?,
        },
    })
}

fn parse_ignored_checks(value: &Value) -> Result<Vec<IgnoredDrcCheck>, DrcError> {
    let values = value
        .as_array()
        .ok_or_else(|| DrcError::InvalidReport("ignored_checks must be an array".to_string()))?;
    values
        .iter()
        .enumerate()
        .map(|(index, value)| {
            let context = format!("ignored_checks[{index}]");
            let object = as_object(value, &context)?;
            Ok(IgnoredDrcCheck {
                key: required_string(object, "key", &context)?,
                description: required_string(object, "description", &context)?,
            })
        })
        .collect()
}

fn as_object<'a>(value: &'a Value, context: &str) -> Result<&'a Map<String, Value>, DrcError> {
    value
        .as_object()
        .ok_or_else(|| DrcError::InvalidReport(format!("{context} must be an object")))
}

fn required_string(
    object: &Map<String, Value>,
    key: &str,
    context: &str,
) -> Result<String, DrcError> {
    object
        .get(key)
        .ok_or_else(|| missing_field(context, key))?
        .as_str()
        .map(ToOwned::to_owned)
        .ok_or_else(|| DrcError::InvalidReport(format!("{context}.{key} must be a string")))
}

fn optional_string(
    object: &Map<String, Value>,
    key: &str,
    context: &str,
) -> Result<Option<String>, DrcError> {
    object.get(key).map_or(Ok(None), |value| {
        value
            .as_str()
            .map(|text| Some(text.to_string()))
            .ok_or_else(|| DrcError::InvalidReport(format!("{context}.{key} must be a string")))
    })
}

fn optional_bool(
    object: &Map<String, Value>,
    key: &str,
    context: &str,
) -> Result<Option<bool>, DrcError> {
    object.get(key).map_or(Ok(None), |value| {
        value
            .as_bool()
            .map(Some)
            .ok_or_else(|| DrcError::InvalidReport(format!("{context}.{key} must be a boolean")))
    })
}

fn required_number(object: &Map<String, Value>, key: &str, context: &str) -> Result<f64, DrcError> {
    object
        .get(key)
        .ok_or_else(|| missing_field(context, key))?
        .as_f64()
        .ok_or_else(|| DrcError::InvalidReport(format!("{context}.{key} must be a number")))
}

fn required_array<'a>(
    object: &'a Map<String, Value>,
    key: &str,
    context: &str,
) -> Result<&'a [Value], DrcError> {
    object
        .get(key)
        .ok_or_else(|| missing_field(context, key))?
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| DrcError::InvalidReport(format!("{context}.{key} must be an array")))
}

fn missing_field(context: &str, key: &str) -> DrcError {
    DrcError::InvalidReport(format!("{context}.{key} is missing"))
}

struct TemporaryWorkspace {
    path: PathBuf,
}

impl TemporaryWorkspace {
    fn create() -> Result<Self, DrcError> {
        let root = std::env::temp_dir();
        let epoch_nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos());
        for _ in 0..32 {
            let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
            let path = root.join(format!(
                "kicad-autoflow-drc-{}-{epoch_nanos}-{sequence}",
                std::process::id()
            ));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self { path }),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(source) => {
                    return Err(DrcError::Io {
                        operation: "failed to create a temporary DRC workspace",
                        source,
                    });
                }
            }
        }
        Err(DrcError::Io {
            operation: "failed to create a unique temporary DRC workspace",
            source: io::Error::new(
                io::ErrorKind::AlreadyExists,
                "all temporary workspace names already exist",
            ),
        })
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TemporaryWorkspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPORT: &str = r#"
    {
      "$schema": "https://schemas.kicad.org/drc.v1.json",
      "source": "fixture.kicad_pcb",
      "date": "2026-08-25T12:00:00Z",
      "kicad_version": "10.0.1",
      "coordinate_units": "mm",
      "included_severities": ["error", "warning", "exclusion"],
      "violations": [
        {
          "type": "clearance",
          "description": "Clearance violation",
          "severity": "error",
          "items": [
            {
              "uuid": "00112233-4455-6677-8899-aabbccddeeff",
              "description": "Track on F.Cu",
              "pos": { "x": 1.25, "y": 2.5 }
            }
          ]
        }
      ],
      "unconnected_items": [
        {
          "type": "unconnected_items",
          "description": "Missing connection",
          "severity": "warning",
          "excluded": true,
          "comment": "intentional test point",
          "items": []
        }
      ],
      "schematic_parity": [],
      "ignored_checks": [
        { "key": "silk_over_copper", "description": "Silkscreen overlap" }
      ]
    }
    "#;

    #[test]
    fn parses_every_drc_section_and_ignored_checks() {
        let report = parse_drc_report(REPORT.as_bytes()).expect("fixture should parse");

        assert_eq!(report.kicad_version, "10.0.1");
        assert_eq!(report.findings.len(), 2);
        assert_eq!(report.ignored_checks.len(), 1);
        assert_eq!(report.findings[0].category, DrcCategory::Violation);
        assert!((report.findings[0].items[0].position.x - 1.25).abs() < f64::EPSILON);
        assert!(report.findings[1].excluded);
        assert_eq!(
            report.findings[1].exclusion_comment.as_deref(),
            Some("intentional test point")
        );
    }

    #[test]
    fn rejects_missing_acceptance_section() {
        let error = parse_drc_report(
            br#"{
              "kicad_version":"10.0.1",
              "coordinate_units":"mm",
              "violations":[],
              "unconnected_items":[]
            }"#,
        )
        .expect_err("missing schematic_parity must fail closed");

        assert!(error.to_string().contains("schematic_parity is missing"));
    }

    #[test]
    fn command_refills_only_the_temporary_copy_and_requests_json() {
        let arguments = drc_arguments(Path::new("copy.kicad_pcb"), Path::new("drc.json"));
        let arguments = arguments
            .iter()
            .map(|argument| argument.to_string_lossy().into_owned())
            .collect::<Vec<_>>();

        assert_eq!(arguments.first().map(String::as_str), Some("pcb"));
        assert!(
            arguments
                .windows(2)
                .any(|pair| pair == ["--format", "json"])
        );
        assert!(
            arguments
                .iter()
                .any(|argument| argument == "--refill-zones")
        );
        assert!(!arguments.iter().any(|argument| argument == "--save-board"));
        assert_eq!(arguments.last().map(String::as_str), Some("copy.kicad_pcb"));
    }

    #[test]
    fn temporary_workspace_is_removed_on_drop() {
        let path = {
            let workspace = TemporaryWorkspace::create().expect("workspace should be created");
            let path = workspace.path().to_path_buf();
            fs::write(path.join("marker"), b"test").expect("marker should be written");
            assert!(path.exists());
            path
        };

        assert!(!path.exists());
    }

    #[test]
    fn board_filename_is_sanitized_to_a_basename() {
        assert_eq!(
            temporary_board_name(Some("/customer/private/board.kicad_pcb")),
            OsString::from("board.kicad_pcb")
        );
        assert_eq!(
            temporary_board_name(Some("unexpected.txt")),
            OsString::from("autoflow-drc.kicad_pcb")
        );
    }

    #[test]
    fn violation_exit_code_is_a_report_result_not_a_process_failure() {
        assert!(is_drc_result_exit_code(Some(5)));
        assert!(!is_drc_result_exit_code(Some(1)));
        assert!(!is_drc_result_exit_code(None));
    }
}
