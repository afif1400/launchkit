package checks

import "fmt"

// FileCoverage describes the eligible paths a file-based check inspected.
type FileCoverage struct {
	Scanned           int      `json:"scanned"`
	Oversized         int      `json:"oversized"`
	Unreadable        int      `json:"unreadable_paths"`
	Bundled           int      `json:"bundled,omitempty"`
	ExcludedLockfiles int      `json:"excluded_lockfiles,omitempty"`
	SizeLimit         int      `json:"size_limit_bytes"`
	Examples          []string `json:"examples,omitempty"`
}

func (c *FileCoverage) example(path, reason string) {
	if len(c.Examples) < 5 {
		c.Examples = append(c.Examples, fmt.Sprintf("Not scanned: %s (%s)", path, reason))
	}
}

// RunServiceCheck attaches shared source-walk evidence when a service search
// did not find a match. Each invocation observes the same immutable scan.
func RunServiceCheck(check Check, ctx Context) (CheckResult, error) {
	var coverage *FileCoverage
	ctx.missingSourceCoverage = &coverage
	result, err := check.Run(ctx)
	if err != nil || coverage == nil || result.Passed || result.Skipped {
		return result, err
	}
	result.FileCoverage = coverage
	if coverage.Unreadable+coverage.Oversized > 0 {
		result.Message += fmt.Sprintf(". Source search incomplete: %d oversized, %d unreadable path(s); %d source file(s) inspected", coverage.Oversized, coverage.Unreadable, coverage.Scanned)
		if result.LiveProbe != "absent_on_page" && result.EvidenceLevel == "" {
			result.Inconclusive = true
		}
	}
	return result, nil
}
