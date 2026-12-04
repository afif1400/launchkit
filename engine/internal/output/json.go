package output

import (
	"encoding/json"
	"io"
	"runtime/debug"

	"github.com/preflightsh/preflight/internal/checks"
)

// SchemaVersion identifies the shape of JSONOutput and of the payload
// published to the dashboard. Consumers can branch on it instead of
// guessing from the fields present. It is bumped only when an existing
// field changes meaning or goes away; adding a field does not count.
//
//	2: skipped and inconclusive outcomes; skipped checks no longer pass.
//	1: the 1.0 contract. Check IDs are snake_case (see catalog.Renames).
//	   Output without a schema_version is from a pre-1.0 CLI, with the old
//	   camelCase IDs.
const SchemaVersion = 2

// JSONOutputter renders the machine-readable report. CLIVersion is the
// version of the binary producing it, stamped into the output.
type JSONOutputter struct {
	CLIVersion   string
	CoreCoverage []CoreCoverage
}

type CoreCoverage struct {
	ID     string `json:"id"`
	Status string `json:"status"`
	Reason string `json:"reason,omitempty"`
}

type JSONOutput struct {
	EngineRevision string            `json:"engine_revision,omitempty"`
	CoreCoverage   []CoreCoverage    `json:"core_coverage,omitempty"`
	SchemaVersion  int               `json:"schema_version"`
	CLIVersion     string            `json:"cli_version,omitempty"`
	Project        string            `json:"project"`
	Summary        Summary           `json:"summary"`
	Checks         []JSONCheckResult `json:"checks"`
}

type JSONCheckResult struct {
	ID            string               `json:"id"`
	Title         string               `json:"title"`
	Passed        bool                 `json:"passed"`
	Skipped       bool                 `json:"skipped,omitempty"`
	Inconclusive  bool                 `json:"inconclusive,omitempty"`
	Severity      string               `json:"severity"`
	Message       string               `json:"message,omitempty"`
	LiveProbe     string               `json:"live_probe,omitempty"`
	FileCoverage  *checks.FileCoverage `json:"file_coverage,omitempty"`
	FindingIDs    []string             `json:"finding_ids,omitempty"`
	EvidenceLevel string               `json:"evidence_level,omitempty"`
	Suggestions   []string             `json:"suggestions,omitempty"`
}

func (j JSONOutputter) Output(w io.Writer, projectName string, results []checks.CheckResult) error {
	output := BuildJSONOutput(projectName, results)
	output.CLIVersion = j.CLIVersion
	if info, ok := debug.ReadBuildInfo(); ok {
		dirty := false
		for _, setting := range info.Settings {
			switch setting.Key {
			case "vcs.revision":
				output.EngineRevision = setting.Value
			case "vcs.modified":
				dirty = setting.Value == "true"
			}
		}
		if dirty && output.EngineRevision != "" {
			output.EngineRevision += "-dirty"
		}
	}
	output.CoreCoverage = j.CoreCoverage

	encoder := json.NewEncoder(w)
	encoder.SetIndent("", "  ")
	return encoder.Encode(output)
}

// BuildJSONOutput maps check results onto the wire format. Kept separate
// from the encoding so the contract can be asserted without doing I/O.
func BuildJSONOutput(projectName string, results []checks.CheckResult) JSONOutput {
	output := JSONOutput{
		SchemaVersion: SchemaVersion,
		Project:       projectName,
		Summary:       CalculateSummary(results),
		Checks:        make([]JSONCheckResult, len(results)),
	}

	for i, r := range results {
		output.Checks[i] = JSONCheckResult{
			ID:      r.ID,
			Title:   r.Title,
			Passed:  r.Passed,
			Skipped: r.Skipped, Inconclusive: r.Inconclusive,
			Severity:     string(r.Severity),
			Message:      r.Message,
			FindingIDs:   r.FindingIDs,
			FileCoverage: r.FileCoverage, Suggestions: r.Suggestions, LiveProbe: r.LiveProbe, EvidenceLevel: r.EvidenceLevel,
		}
	}

	return output
}
