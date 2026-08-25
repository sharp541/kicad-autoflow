//! Read-only board summary used by the initial preflight action.

/// Counts of board objects relevant to routing and ground treatment.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct BoardSummary {
    pub footprints: usize,
    pub pads: usize,
    pub tracks: usize,
    pub vias: usize,
    pub zones: usize,
    pub nets: usize,
}

impl BoardSummary {
    /// Builds a summary from `KiCad` object-type buckets.
    ///
    /// `KiCad` exposes straight tracks and arc tracks as separate object types. They are
    /// combined here because both occupy routed copper and must be considered together
    /// by future planners.
    pub fn from_type_buckets<'a>(
        nets: usize,
        buckets: impl IntoIterator<Item = (&'a str, usize)>,
    ) -> Self {
        let mut summary = Self {
            nets,
            ..Self::default()
        };

        for (object_type, count) in buckets {
            match object_type {
                "KOT_PCB_FOOTPRINT" => summary.footprints += count,
                "KOT_PCB_PAD" => summary.pads += count,
                "KOT_PCB_TRACE" | "KOT_PCB_ARC" => summary.tracks += count,
                "KOT_PCB_VIA" => summary.vias += count,
                "KOT_PCB_ZONE" => summary.zones += count,
                _ => {}
            }
        }

        summary
    }
}

impl std::fmt::Display for BoardSummary {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(formatter, "KiCad Autoflow preflight")?;
        writeln!(
            formatter,
            "  footprints={}, pads={}, nets={}",
            self.footprints, self.pads, self.nets
        )?;
        writeln!(
            formatter,
            "  tracks={}, vias={}, zones={}",
            self.tracks, self.vias, self.zones
        )?;
        write!(formatter, "No board changes were made.")
    }
}

#[cfg(test)]
mod tests {
    use super::BoardSummary;

    #[test]
    fn summarizes_routing_objects_and_ignores_unrelated_types() {
        let summary = BoardSummary::from_type_buckets(
            4,
            [
                ("KOT_PCB_FOOTPRINT", 2),
                ("KOT_PCB_PAD", 8),
                ("KOT_PCB_TRACE", 3),
                ("KOT_PCB_ARC", 2),
                ("KOT_PCB_VIA", 1),
                ("KOT_PCB_ZONE", 2),
                ("KOT_PCB_TEXT", 99),
            ],
        );

        assert_eq!(
            summary,
            BoardSummary {
                footprints: 2,
                pads: 8,
                tracks: 5,
                vias: 1,
                zones: 2,
                nets: 4,
            }
        );
    }

    #[test]
    fn format_explicitly_states_that_analysis_is_read_only() {
        let text = BoardSummary::default().to_string();

        assert!(text.contains("No board changes were made."));
    }
}
