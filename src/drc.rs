//! KiCad-independent DRC result types and acceptance queries.

use std::cmp::Ordering;
use std::fmt::Display;

/// Section of the `KiCad` DRC report containing a finding.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum DrcCategory {
    Violation,
    Unconnected,
    SchematicParity,
}

impl Display for DrcCategory {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Violation => write!(formatter, "violation"),
            Self::Unconnected => write!(formatter, "unconnected"),
            Self::SchematicParity => write!(formatter, "schematic-parity"),
        }
    }
}

/// Severity assigned by `KiCad` to a DRC finding.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum DrcSeverity {
    Error,
    Warning,
}

impl Display for DrcSeverity {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Error => write!(formatter, "ERROR"),
            Self::Warning => write!(formatter, "WARNING"),
        }
    }
}

/// Position in the user-facing units selected for the DRC report.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DrcPosition {
    pub x: f64,
    pub y: f64,
}

/// Board item referenced by a DRC finding.
#[derive(Clone, Debug, PartialEq)]
pub struct DrcAffectedItem {
    pub uuid: String,
    pub description: String,
    pub position: DrcPosition,
}

/// One problem from any of `KiCad`'s three PCB DRC result sections.
#[derive(Clone, Debug, PartialEq)]
pub struct DrcFinding {
    pub category: DrcCategory,
    pub finding_type: String,
    pub description: String,
    pub severity: DrcSeverity,
    pub excluded: bool,
    pub exclusion_comment: Option<String>,
    pub items: Vec<DrcAffectedItem>,
}

/// Check disabled in the board's violation-severity settings.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct IgnoredDrcCheck {
    pub key: String,
    pub description: String,
}

/// Structured result of running `KiCad`'s DRC engine.
#[derive(Clone, Debug, PartialEq)]
pub struct DrcReport {
    pub kicad_version: String,
    pub coordinate_units: String,
    pub findings: Vec<DrcFinding>,
    pub ignored_checks: Vec<IgnoredDrcCheck>,
}

/// Acceptance comparison between the untouched board and a staged route candidate.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DrcComparison {
    pub baseline_unconnected: usize,
    pub candidate_unconnected: usize,
    pub new_active_findings: usize,
}

impl DrcComparison {
    #[must_use]
    pub fn accepted(&self) -> bool {
        self.candidate_unconnected < self.baseline_unconnected && self.new_active_findings == 0
    }
}

impl Display for DrcComparison {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "KiCad Autoflow DRC comparison\n  unconnected: {} -> {}\n  new active findings: {}\n  acceptance: {}",
            self.baseline_unconnected,
            self.candidate_unconnected,
            self.new_active_findings,
            if self.accepted() { "PASS" } else { "FAIL" }
        )
    }
}

impl DrcReport {
    /// Constructs a report in a stable order independent of `KiCad`'s output ordering.
    #[must_use]
    pub fn new(
        kicad_version: String,
        coordinate_units: String,
        mut findings: Vec<DrcFinding>,
        mut ignored_checks: Vec<IgnoredDrcCheck>,
    ) -> Self {
        findings.sort_by(compare_findings);
        ignored_checks.sort_by(|left, right| {
            left.key
                .cmp(&right.key)
                .then_with(|| left.description.cmp(&right.description))
        });
        Self {
            kicad_version,
            coordinate_units,
            findings,
            ignored_checks,
        }
    }

    #[must_use]
    pub fn category_count(&self, category: DrcCategory) -> usize {
        self.findings
            .iter()
            .filter(|finding| finding.category == category)
            .count()
    }

    #[must_use]
    pub fn severity_count(&self, severity: DrcSeverity) -> usize {
        self.findings
            .iter()
            .filter(|finding| !finding.excluded && finding.severity == severity)
            .count()
    }

    #[must_use]
    pub fn excluded_count(&self) -> usize {
        self.findings
            .iter()
            .filter(|finding| finding.excluded)
            .count()
    }

    /// True when `KiCad` reported at least one non-excluded error or warning.
    #[must_use]
    pub fn has_active_findings(&self) -> bool {
        self.findings.iter().any(|finding| !finding.excluded)
    }

    #[must_use]
    pub fn compare_candidate(&self, candidate: &Self) -> DrcComparison {
        let new_active_findings = self.new_active_findings(candidate).len();
        DrcComparison {
            baseline_unconnected: self.category_count(DrcCategory::Unconnected),
            candidate_unconnected: candidate.category_count(DrcCategory::Unconnected),
            new_active_findings,
        }
    }

    #[must_use]
    pub fn new_active_findings<'a>(&self, candidate: &'a Self) -> Vec<&'a DrcFinding> {
        let baseline_active = self
            .findings
            .iter()
            .filter(|finding| !finding.excluded)
            .map(finding_key)
            .collect::<Vec<_>>();
        candidate
            .findings
            .iter()
            .filter(|finding| {
                !finding.excluded
                    && finding.category != DrcCategory::Unconnected
                    && !baseline_active.contains(&finding_key(finding))
            })
            .collect()
    }
}

fn finding_key(finding: &DrcFinding) -> (DrcCategory, &str, &str, DrcSeverity, Vec<&str>) {
    (
        finding.category,
        finding.finding_type.as_str(),
        finding.description.as_str(),
        finding.severity,
        finding
            .items
            .iter()
            .map(|item| item.uuid.as_str())
            .collect(),
    )
}

impl Display for DrcReport {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(formatter, "KiCad Autoflow DRC baseline")?;
        writeln!(
            formatter,
            "  KiCad: {}, coordinate units: {}",
            self.kicad_version, self.coordinate_units
        )?;
        writeln!(
            formatter,
            "  violations={}, unconnected={}, schematic parity={}",
            self.category_count(DrcCategory::Violation),
            self.category_count(DrcCategory::Unconnected),
            self.category_count(DrcCategory::SchematicParity)
        )?;
        writeln!(
            formatter,
            "  active errors={}, active warnings={}, exclusions={}, ignored checks={}",
            self.severity_count(DrcSeverity::Error),
            self.severity_count(DrcSeverity::Warning),
            self.excluded_count(),
            self.ignored_checks.len()
        )?;

        if self.findings.is_empty() {
            write!(formatter, "  No DRC findings were reported.")?;
        } else {
            writeln!(formatter, "Findings:")?;
            for finding in &self.findings {
                let exclusion = if finding.excluded { " EXCLUDED" } else { "" };
                writeln!(
                    formatter,
                    "  {} [{}{}] [{}] {}",
                    finding.severity,
                    finding.category,
                    exclusion,
                    finding.finding_type,
                    finding.description
                )?;
            }
        }

        if !self.ignored_checks.is_empty() {
            writeln!(formatter)?;
            writeln!(formatter, "Ignored checks:")?;
            for check in &self.ignored_checks {
                writeln!(formatter, "  [{}] {}", check.key, check.description)?;
            }
        }

        Ok(())
    }
}

fn compare_findings(left: &DrcFinding, right: &DrcFinding) -> Ordering {
    left.category
        .cmp(&right.category)
        .then_with(|| left.severity.cmp(&right.severity))
        .then_with(|| left.finding_type.cmp(&right.finding_type))
        .then_with(|| left.description.cmp(&right.description))
        .then_with(|| {
            left.items
                .iter()
                .map(|item| item.uuid.as_str())
                .cmp(right.items.iter().map(|item| item.uuid.as_str()))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finding(category: DrcCategory, severity: DrcSeverity, excluded: bool) -> DrcFinding {
        DrcFinding {
            category,
            finding_type: "clearance".to_string(),
            description: "clearance violation".to_string(),
            severity,
            excluded,
            exclusion_comment: None,
            items: Vec::new(),
        }
    }

    #[test]
    fn counts_all_sections_but_only_active_severities() {
        let report = DrcReport::new(
            "10.0.1".to_string(),
            "mm".to_string(),
            vec![
                finding(DrcCategory::Unconnected, DrcSeverity::Error, false),
                finding(DrcCategory::Violation, DrcSeverity::Warning, true),
            ],
            vec![IgnoredDrcCheck {
                key: "silk_over_copper".to_string(),
                description: "Silkscreen overlap".to_string(),
            }],
        );

        assert_eq!(report.category_count(DrcCategory::Violation), 1);
        assert_eq!(report.category_count(DrcCategory::Unconnected), 1);
        assert_eq!(report.severity_count(DrcSeverity::Error), 1);
        assert_eq!(report.severity_count(DrcSeverity::Warning), 0);
        assert_eq!(report.excluded_count(), 1);
        assert!(report.has_active_findings());
    }

    #[test]
    fn stable_sorting_and_formatting_show_acceptance_relevant_counts() {
        let report = DrcReport::new(
            "10.0.1".to_string(),
            "mm".to_string(),
            vec![
                finding(DrcCategory::Unconnected, DrcSeverity::Error, false),
                finding(DrcCategory::Violation, DrcSeverity::Warning, false),
            ],
            Vec::new(),
        );
        let text = report.to_string();

        assert_eq!(report.findings[0].category, DrcCategory::Violation);
        assert!(text.contains("violations=1, unconnected=1"));
        assert!(text.contains("active errors=1, active warnings=1"));
    }

    #[test]
    fn empty_report_is_an_acceptance_candidate() {
        let report = DrcReport::new(
            "10.0.1".to_string(),
            "mm".to_string(),
            Vec::new(),
            Vec::new(),
        );

        assert!(!report.has_active_findings());
        assert!(
            report
                .to_string()
                .contains("No DRC findings were reported.")
        );
    }

    #[test]
    fn candidate_passes_only_when_connections_improve_without_new_findings() {
        let baseline = DrcReport::new(
            "10.0.5".to_string(),
            "mm".to_string(),
            vec![
                finding(DrcCategory::Unconnected, DrcSeverity::Error, false),
                finding(DrcCategory::Unconnected, DrcSeverity::Error, false),
            ],
            Vec::new(),
        );
        let candidate = DrcReport::new(
            "10.0.5".to_string(),
            "mm".to_string(),
            vec![finding(DrcCategory::Unconnected, DrcSeverity::Error, false)],
            Vec::new(),
        );
        let comparison = baseline.compare_candidate(&candidate);
        assert!(comparison.accepted());
        assert_eq!(comparison.baseline_unconnected, 2);
        assert_eq!(comparison.candidate_unconnected, 1);
    }

    #[test]
    fn candidate_rejects_a_new_non_connectivity_finding() {
        let baseline = DrcReport::new(
            "10.0.5".to_string(),
            "mm".to_string(),
            vec![finding(DrcCategory::Unconnected, DrcSeverity::Error, false)],
            Vec::new(),
        );
        let candidate = DrcReport::new(
            "10.0.5".to_string(),
            "mm".to_string(),
            vec![finding(DrcCategory::Violation, DrcSeverity::Error, false)],
            Vec::new(),
        );
        let comparison = baseline.compare_candidate(&candidate);
        assert!(!comparison.accepted());
        assert_eq!(comparison.new_active_findings, 1);
    }
}
