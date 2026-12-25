import { CheckCircle2, CircleDashed, Terminal, XCircle } from "lucide-react";
import { SpotlightCard } from "@/components/micro/spotlight-card";
import { StatusDot } from "@/components/micro/status-dot";
import { SectionHeading } from "@/components/site/SectionHeading";

function AgentVisual() {
  return (
    <div className="w-full max-w-[390px] space-y-3">
      <div className="ml-auto w-fit rounded-2xl rounded-br-sm border border-border bg-background px-4 py-2.5 text-[14px] text-foreground shadow-xs">
        Is this app ready to share?
      </div>

      <div className="space-y-2.5 rounded-2xl rounded-bl-sm border border-border-strong bg-background p-4 shadow-xs">
        <div className="flex items-center gap-2 text-[13.5px] font-medium text-foreground">
          <Terminal className="size-4 shrink-0 text-muted-foreground" aria-hidden="true" />
          <span>Running launchkit review</span>
        </div>
        <div className="flex items-center justify-between gap-2 rounded-xl bg-surface-2/75 px-3.5 py-2 text-[13.5px]">
          <span className="truncate text-muted-foreground">STORE_REGION &amp; console.log</span>
          <span className="shrink-0 font-medium text-warning">2 fixed</span>
        </div>
        <div className="flex items-center gap-2 text-[13.5px] font-medium text-success">
          <StatusDot status="online" showLabel={false} size="sm" aria-hidden="true" />
          <span>Re-verified · ready to launch</span>
        </div>
      </div>
    </div>
  );
}

function ReportVisual() {
  return (
    <div className="w-full max-w-[390px] overflow-hidden rounded-2xl border border-border bg-background shadow-xs">
      <div className="flex items-center justify-between border-b border-border bg-surface-2/50 px-4 py-2.5">
        <div className="flex items-center gap-1.5" aria-hidden="true">
          <span className="size-2 rounded-full bg-border-strong" />
          <span className="size-2 rounded-full bg-border-strong" />
          <span className="size-2 rounded-full bg-border-strong" />
        </div>
        <span className="font-mono text-[12.5px] text-muted-foreground">report.html</span>
        <span className="rounded-full bg-success-soft px-2.5 py-0.5 text-[12px] font-medium text-success">
          Offline
        </span>
      </div>

      <div className="space-y-3.5 p-4">
        <div className="grid grid-cols-3 gap-2 text-center">
          <div className="rounded-xl bg-surface-2/55 px-2.5 py-2.5">
            <div className="text-[20px] font-semibold tracking-[-0.03em] text-foreground tabular-nums">
              0
            </div>
            <div className="text-[12.5px] text-muted-foreground">Failed</div>
          </div>
          <div className="rounded-xl bg-surface-2/55 px-2.5 py-2.5">
            <div className="text-[20px] font-semibold tracking-[-0.03em] text-foreground tabular-nums">
              0
            </div>
            <div className="text-[12.5px] text-muted-foreground">Warnings</div>
          </div>
          <div className="rounded-xl bg-success-soft/65 px-2.5 py-2.5">
            <div className="text-[20px] font-semibold tracking-[-0.03em] text-success tabular-nums">
              19
            </div>
            <div className="text-[12.5px] text-success">Passed</div>
          </div>
        </div>

        <div className="h-2 overflow-hidden rounded-full bg-surface-2">
          <div className="h-full w-full rounded-full bg-success" />
        </div>
      </div>
    </div>
  );
}

function CiDiffVisual() {
  return (
    <div className="w-full max-w-[390px] space-y-2.5">
      <div className="flex items-center justify-between gap-3 rounded-xl border border-success/25 bg-background px-4 py-3 shadow-xs">
        <div className="flex items-center gap-2.5">
          <CheckCircle2 className="size-[18px] shrink-0 text-success" aria-hidden="true" />
          <span className="text-[14px] font-medium text-foreground">STORE_REGION added</span>
        </div>
        <span className="rounded-full bg-success-soft px-2.5 py-0.5 text-[12.5px] font-medium text-success">
          Resolved
        </span>
      </div>

      <div className="flex items-center justify-between gap-3 rounded-xl border border-destructive/25 bg-background px-4 py-3 shadow-xs">
        <div className="flex items-center gap-2.5">
          <XCircle className="size-[18px] shrink-0 text-destructive" aria-hidden="true" />
          <span className="text-[14px] font-medium text-foreground">New key in src/api.ts</span>
        </div>
        <span className="rounded-full bg-danger-soft px-2.5 py-0.5 text-[12.5px] font-medium text-destructive">
          Blocks PR
        </span>
      </div>
    </div>
  );
}

function CoverageVisual() {
  return (
    <div className="w-full max-w-[390px] space-y-2.5">
      <div className="flex items-center justify-between gap-3 rounded-xl border border-border bg-background px-4 py-3 shadow-xs">
        <div className="flex items-center gap-2.5">
          <CheckCircle2 className="size-[18px] shrink-0 text-success" aria-hidden="true" />
          <span className="text-[14px] font-medium text-foreground">Secrets scan</span>
        </div>
        <span className="text-[13.5px] font-medium text-success">4 files checked</span>
      </div>

      <div className="flex items-center justify-between gap-3 rounded-xl border border-sky/30 bg-background px-4 py-3 shadow-xs">
        <div className="flex items-center gap-2.5">
          <CircleDashed className="size-[18px] shrink-0 text-sky" aria-hidden="true" />
          <span className="text-[14px] font-medium text-foreground">Dependency audit</span>
        </div>
        <span className="rounded-full bg-info-soft px-2.5 py-0.5 text-[12.5px] font-medium text-sky">
          Unverified
        </span>
      </div>
    </div>
  );
}

export function BentoSection() {
  return (
    <section
      id="how"
      aria-labelledby="how-heading"
      className="scroll-mt-20 border-t border-border py-18 sm:py-24"
    >
      <div className="site-wrap">
        <SectionHeading id="how-heading" title="One scan." muted="Four ways to read it.">
          The same local scan drives your terminal, a self-contained HTML report, CI regression
          gating, and your coding agent.
        </SectionHeading>

        <div className="grid grid-cols-1 gap-5 md:grid-cols-2">
          <SpotlightCard tone="neutral" intensity={0.05} className="flex flex-col p-0">
            <div className="flex min-h-[220px] items-center justify-center border-b border-border bg-surface-2/45 px-6 py-7 md:h-[246px]">
              <AgentVisual />
            </div>
            <div className="p-6 sm:p-7">
              <h3 className="text-[18px] font-semibold tracking-[-0.025em] text-foreground">
                Ask your coding agent before you share
              </h3>
              <p className="mt-2 text-[15px] leading-[1.6] text-muted-foreground">
                Install the skill once, then ask Claude Code, Cursor, or Codex if your app is ready.
                It runs Launchkit, fixes what fails, and re-runs to confirm.
              </p>
            </div>
          </SpotlightCard>

          <SpotlightCard tone="neutral" intensity={0.05} className="flex flex-col p-0">
            <div className="flex min-h-[220px] items-center justify-center border-b border-border bg-surface-2/45 px-6 py-7 md:h-[246px]">
              <ReportVisual />
            </div>
            <div className="p-6 sm:p-7">
              <h3 className="text-[18px] font-semibold tracking-[-0.025em] text-foreground">
                Standalone report with zero external requests
              </h3>
              <p className="mt-2 text-[15px] leading-[1.6] text-muted-foreground">
                Every review writes a self-contained HTML report right beside the raw JSON output.
                Open it offline locally or save it as a CI build artifact.
              </p>
            </div>
          </SpotlightCard>

          <SpotlightCard tone="neutral" intensity={0.05} className="flex flex-col p-0">
            <div className="flex min-h-[220px] items-center justify-center border-b border-border bg-surface-2/45 px-6 py-7 md:h-[246px]">
              <CiDiffVisual />
            </div>
            <div className="p-6 sm:p-7">
              <h3 className="text-[18px] font-semibold tracking-[-0.025em] text-foreground">
                Gate pull requests on new regressions
              </h3>
              <p className="mt-2 text-[15px] leading-[1.6] text-muted-foreground">
                Compare against a baseline from your default branch so CI only blocks when a pull
                request introduces new findings or drops coverage.
              </p>
            </div>
          </SpotlightCard>

          <SpotlightCard tone="neutral" intensity={0.05} className="flex flex-col p-0">
            <div className="flex min-h-[220px] items-center justify-center border-b border-border bg-surface-2/45 px-6 py-7 md:h-[246px]">
              <CoverageVisual />
            </div>
            <div className="p-6 sm:p-7">
              <h3 className="text-[18px] font-semibold tracking-[-0.025em] text-foreground">
                Say only what was actually checked
              </h3>
              <p className="mt-2 text-[15px] leading-[1.6] text-muted-foreground">
                Missing lockfiles, oversized files, or blocked probes are clearly marked Unverified
                instead of quietly reporting a false pass.
              </p>
            </div>
          </SpotlightCard>
        </div>
      </div>
    </section>
  );
}
