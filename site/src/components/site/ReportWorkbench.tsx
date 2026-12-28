import {
  ArrowLeft,
  ArrowRight,
  CheckCircle2,
  FileCode2,
  ShieldAlert,
  ShieldCheck,
} from "lucide-react";
import { useState } from "react";
import { CopyButton } from "@/components/micro/copy-button";
import { RollingCounter } from "@/components/micro/rolling-counter";
import { useSiteSound } from "@/components/site/SiteProviders";
import {
  Accordion,
  AccordionHeader,
  AccordionItem,
  AccordionPanel,
  AccordionTrigger,
} from "@/components/ui/accordion";
import { Button } from "@/components/ui/button";
import { Meter, MeterIndicator, MeterTrack } from "@/components/ui/meter";
import { SegmentedControl, SegmentedControlItem } from "@/components/ui/segmented-control";
import { type CheckStatus, SAMPLE_RUNS } from "@/data/sample-runs";
import { cn } from "@/lib/utils";

const STATUS_META: Record<
  CheckStatus,
  { label: string; dot: string; text: string; badge: string }
> = {
  failed: {
    label: "Failed",
    dot: "bg-destructive",
    text: "text-destructive",
    badge: "bg-danger-soft text-destructive",
  },
  warning: {
    label: "Warning",
    dot: "bg-warning",
    text: "text-warning",
    badge: "bg-warning-soft text-warning",
  },
  unverified: {
    label: "Unverified",
    dot: "bg-sky",
    text: "text-sky",
    badge: "bg-info-soft text-sky",
  },
  skipped: {
    label: "Skipped",
    dot: "bg-ink-3",
    text: "text-ink-3",
    badge: "bg-surface-2 text-ink-3",
  },
  passed: {
    label: "Passed",
    dot: "bg-success",
    text: "text-success",
    badge: "bg-success-soft text-success",
  },
};

type StatusFilter = "all" | "warning" | "unverified" | "passed";

export function ReportWorkbench() {
  const [runId, setRunId] = useState<"first" | "fixed">("first");
  const [statusFilter, setStatusFilter] = useState<StatusFilter>("all");
  const { enabled: soundEnabled } = useSiteSound();
  const run = SAMPLE_RUNS[runId];
  const coveragePct = Math.round((run.coreRan / run.coreTotal) * 100);
  const isFixed = runId === "fixed";

  const switchRun = (next: "first" | "fixed") => {
    setRunId(next);
    setStatusFilter("all");
  };

  const visibleFindings =
    statusFilter === "all"
      ? run.findings
      : run.findings.filter((item) => item.status === statusFilter);

  const filterCounts = {
    all: run.findings.length,
    warning: run.findings.filter((f) => f.status === "warning").length,
    unverified: run.findings.filter((f) => f.status === "unverified").length,
    passed: run.findings.filter((f) => f.status === "passed").length,
  };

  return (
    <div className="overflow-hidden rounded-2xl border border-border bg-card shadow-xs">
      {/* Top control bar */}
      <div className="flex flex-col justify-between gap-4 border-b border-border bg-surface-2/45 px-5 py-4 lg:flex-row lg:items-center lg:px-6">
        <SegmentedControl
          size="md"
          sound={soundEnabled}
          value={runId}
          onValueChange={(next) => {
            if (next === "first" || next === "fixed") switchRun(next);
          }}
          aria-label="Compare before and after fix"
        >
          <SegmentedControlItem value="first">Before fixes</SegmentedControlItem>
          <SegmentedControlItem value="fixed">After fixes</SegmentedControlItem>
        </SegmentedControl>

        <div className="flex min-w-0 items-center justify-between gap-3 rounded-xl border border-border bg-background px-3.5 py-2 lg:max-w-[38rem]">
          <code className="overflow-x-auto whitespace-nowrap font-mono text-[13px] text-foreground scrollbar-hide">
            <span className="select-none text-ink-3">$ </span>
            {run.command}
          </code>
          <CopyButton
            value={run.command}
            variant="ghost"
            size="sm"
            sound={soundEnabled}
            aria-label="Copy sample command"
            className="h-7 shrink-0 rounded-md px-2 text-[12.5px] text-muted-foreground hover:text-foreground"
          >
            Copy
          </CopyButton>
        </div>
      </div>

      {/* Report body */}
      <div className="bg-background/60 p-5 sm:p-7">
        {/* Verdict summary + direct next-step action */}
        <div className="flex flex-col justify-between gap-4 sm:flex-row sm:items-center">
          <div className="flex items-start gap-3.5">
            <span
              className={cn(
                "mt-0.5 inline-flex size-10 shrink-0 items-center justify-center rounded-xl",
                isFixed ? "bg-success-soft text-success" : "bg-warning-soft text-warning",
              )}
            >
              {isFixed ? (
                <ShieldCheck className="size-5" aria-hidden="true" />
              ) : (
                <ShieldAlert className="size-5" aria-hidden="true" />
              )}
            </span>
            <div>
              <h3 className="text-[19px] font-semibold tracking-[-0.025em] text-foreground">
                {isFixed
                  ? "Ready to launch — all changes verified"
                  : "Review required before launch"}
              </h3>
              <p className="mt-1 text-[15px] leading-[1.6] text-muted-foreground">
                {isFixed
                  ? "Comparing against the baseline confirms every finding is resolved with no regressions."
                  : "Found a missing env variable, a stray console.log, no custom 404 page, and an unaudited package.json."}
              </p>
            </div>
          </div>

          <Button
            variant={isFixed ? "outline" : "primary"}
            size="sm"
            sound={soundEnabled}
            onClick={() => switchRun(isFixed ? "first" : "fixed")}
            className="h-9 shrink-0 self-start px-4 text-[13.5px] sm:self-center"
          >
            {isFixed ? (
              <>
                <ArrowLeft className="size-3.5" aria-hidden="true" />
                View original scan
              </>
            ) : (
              <>
                See after fixes
                <ArrowRight className="size-3.5" aria-hidden="true" />
              </>
            )}
          </Button>
        </div>

        {/* 5 status counters */}
        <dl className="mt-6 grid grid-cols-2 gap-3 sm:grid-cols-5">
          {(["failed", "warning", "unverified", "skipped", "passed"] as const).map((key) => {
            const count = run.counts[key];
            const meta = STATUS_META[key];
            return (
              <div key={key} className="rounded-xl border border-border bg-card px-4 py-3">
                <dt className="flex items-center gap-2 text-[13px] font-medium text-muted-foreground">
                  <span className={cn("size-2 rounded-full", meta.dot)} aria-hidden="true" />
                  {meta.label}
                </dt>
                <dd className={cn("mt-1.5", count === 0 ? "text-ink-3/45" : "text-foreground")}>
                  <RollingCounter value={count} size="md" className="text-[26px]" />
                </dd>
              </div>
            );
          })}
        </dl>

        {/* Core coverage meter */}
        <div className="mt-6 flex flex-col gap-2">
          <div className="flex items-center justify-between text-[14px]">
            <span className="text-muted-foreground">
              <strong className="font-semibold text-foreground tabular-nums">{run.coreRan}</strong>{" "}
              of {run.coreTotal} core checks produced a verdict
            </span>
            <span className="font-mono text-[13.5px] font-medium text-foreground tabular-nums">
              {coveragePct}%
            </span>
          </div>
          <Meter
            value={run.coreRan}
            min={0}
            max={run.coreTotal}
            tone={isFixed ? "success" : "warning"}
            size="md"
            aria-label="Core check coverage"
            className="gap-0"
          >
            <MeterTrack>
              <MeterIndicator />
            </MeterTrack>
          </Meter>
        </div>

        {/* Resolved transitions banner when viewing After fixes */}
        {run.changes.length > 0 ? (
          <div className="mt-6 rounded-xl border border-success/25 bg-success-soft/45 p-4">
            <div className="mb-3 flex flex-wrap items-center justify-between gap-2 text-[14px]">
              <span className="font-semibold text-foreground">Resolved since baseline</span>
              <span className="font-medium text-success">{run.changes.length} checks improved</span>
            </div>
            <div className="flex flex-wrap gap-2">
              {run.changes.map((ch) => (
                <span
                  key={ch.id}
                  className="inline-flex items-center gap-2 rounded-full border border-border bg-card px-3.5 py-1.5 text-[13.5px]"
                >
                  <span className="font-medium text-foreground">{ch.title}</span>
                  <span className={cn("font-medium", STATUS_META[ch.from].text)}>
                    {STATUS_META[ch.from].label}
                  </span>
                  <ArrowRight className="size-3.5 text-ink-3" aria-hidden="true" />
                  <span className={cn("font-medium", STATUS_META[ch.to].text)}>
                    {STATUS_META[ch.to].label}
                  </span>
                </span>
              ))}
            </div>
          </div>
        ) : null}

        {/* Status filter pills above findings */}
        <div className="mt-6 flex flex-wrap items-center justify-between gap-3">
          <div className="flex flex-wrap items-center gap-1.5">
            {(
              [
                { id: "all", label: `All (${filterCounts.all})` },
                { id: "warning", label: `Warnings (${filterCounts.warning})` },
                { id: "unverified", label: `Unverified (${filterCounts.unverified})` },
                { id: "passed", label: `Passed (${filterCounts.passed})` },
              ] as const
            )
              .filter((pill) => pill.id === "all" || filterCounts[pill.id] > 0)
              .map((pill) => {
                const active = statusFilter === pill.id;
                return (
                  <button
                    key={pill.id}
                    type="button"
                    onClick={() => setStatusFilter(pill.id)}
                    className={cn(
                      "rounded-full border px-3 py-1 text-[13px] font-medium transition-colors",
                      active
                        ? "border-foreground bg-foreground text-background"
                        : "border-border bg-card text-muted-foreground hover:border-border-strong hover:text-foreground",
                    )}
                  >
                    {pill.label}
                  </button>
                );
              })}
          </div>
          <span className="text-[13px] text-ink-3">Click any check to inspect evidence</span>
        </div>

        {/* Expandable check findings */}
        <div className="mt-3">
          <Accordion
            key={`${runId}-${statusFilter}`}
            variant="bordered"
            sound={soundEnabled}
            defaultValue={visibleFindings[0] ? [visibleFindings[0].id] : []}
          >
            {visibleFindings.map((item) => {
              const meta = STATUS_META[item.status];
              return (
                <AccordionItem key={item.id} value={item.id}>
                  <AccordionHeader>
                    <AccordionTrigger className="py-3.5 text-[15px]">
                      <div className="flex min-w-0 flex-1 items-center justify-between gap-3 pr-2">
                        <div className="flex min-w-0 items-center gap-3">
                          <span
                            className={cn("size-2.5 shrink-0 rounded-full", meta.dot)}
                            aria-hidden="true"
                          />
                          <span className="truncate font-medium text-foreground">{item.title}</span>
                        </div>
                        <span
                          className={cn(
                            "shrink-0 rounded-full px-2.5 py-0.5 text-[12.5px] font-medium",
                            meta.badge,
                          )}
                        >
                          {meta.label}
                        </span>
                      </div>
                    </AccordionTrigger>
                  </AccordionHeader>
                  <AccordionPanel>
                    <div className="space-y-3 pl-5.5">
                      <p className="text-[14.5px] leading-[1.6] text-foreground">{item.message}</p>
                      {item.evidence ? (
                        <p className="flex items-center gap-2 text-[14px] text-muted-foreground">
                          <FileCode2 className="size-4 shrink-0 text-ink-3" aria-hidden="true" />
                          {item.evidence}
                        </p>
                      ) : null}
                      {item.suggestions?.length ? (
                        <ul className="space-y-2 pt-0.5">
                          {item.suggestions.map((sug) => (
                            <li
                              key={sug}
                              className="flex items-start gap-2.5 rounded-xl border border-border bg-surface-2/50 px-3.5 py-2.5 font-mono text-[13.5px] text-foreground"
                            >
                              <span className="text-ink-3" aria-hidden="true">
                                →
                              </span>
                              <span>{sug}</span>
                            </li>
                          ))}
                        </ul>
                      ) : null}
                      {item.status === "passed" && !item.suggestions?.length ? (
                        <p className="flex items-center gap-2 text-[14px] font-medium text-success">
                          <CheckCircle2 className="size-4" aria-hidden="true" />
                          Verified locally
                        </p>
                      ) : null}
                    </div>
                  </AccordionPanel>
                </AccordionItem>
              );
            })}
          </Accordion>
        </div>
      </div>
    </div>
  );
}
