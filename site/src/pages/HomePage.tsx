import {
  AlertTriangle,
  ArrowRight,
  ArrowUpRight,
  CheckCircle2,
  CircleDashed,
  FileDiff,
  ShieldCheck,
} from "lucide-react";
import { useEffect, useState } from "react";
import { BentoSection } from "@/components/site/BentoSection";
import { CatalogExplorer } from "@/components/site/CatalogExplorer";
import { CodeCard } from "@/components/site/CodeCard";
import { InstallBar } from "@/components/site/InstallBar";
import { LaunchFilm } from "@/components/site/LaunchFilm";
import { ReportWorkbench } from "@/components/site/ReportWorkbench";
import { SectionHeading } from "@/components/site/SectionHeading";
import { SiteFooter } from "@/components/site/SiteFooter";
import { SiteHeader } from "@/components/site/SiteHeader";
import { useSiteSound } from "@/components/site/SiteProviders";
import { Button } from "@/components/ui/button";
import { SegmentedControl, SegmentedControlItem } from "@/components/ui/segmented-control";
import { Tabs, TabsList, TabsPanel, TabsTab } from "@/components/ui/tabs";
import { cn } from "@/lib/utils";

const REPO_URL = "https://github.com/afif1400/launchkit";

type HeroStep = "scan" | "fix" | "verify";

const HERO_SCAN_ROWS = [
  {
    name: "Environment variables",
    detail: "STORE_REGION is documented in .env.example but missing in .env",
    status: "warning" as const,
    badge: "Warning",
  },
  {
    name: "Debug statements",
    detail: "Found console.log in app/page.tsx:2",
    status: "warning" as const,
    badge: "Warning",
  },
  {
    name: "Error pages",
    detail: "No custom 404 page found (create app/not-found.tsx)",
    status: "warning" as const,
    badge: "Warning",
  },
  {
    name: "Dependency audit",
    detail: "package.json has no lockfile to audit",
    status: "unverified" as const,
    badge: "Unverified",
  },
  {
    name: "Secrets scan",
    detail: "No API keys or tokens detected across 4 committable files",
    status: "passed" as const,
    badge: "Passed",
  },
] as const;

const HERO_FIX_ROWS = [
  {
    file: ".env",
    change: "+ STORE_REGION=us-east-1",
    kind: "add" as const,
    note: "Matches .env.example",
  },
  {
    file: "app/page.tsx",
    change: "- console.log(checkoutSession)",
    kind: "remove" as const,
    note: "Removed debug log",
  },
  {
    file: "app/not-found.tsx",
    change: "+ export default function NotFound() { … }",
    kind: "add" as const,
    note: "Custom 404 route added",
  },
  {
    file: "package-lock.json",
    change: "+ Committed lockfile for npm audit",
    kind: "add" as const,
    note: "Dependencies now auditable",
  },
] as const;

const HERO_VERIFY_ROWS = [
  {
    name: "Environment variables",
    detail: "All .env.example keys present in .env",
  },
  {
    name: "Debug statements",
    detail: "No debug statements found across 2 source files",
  },
  {
    name: "Error pages",
    detail: "Custom 404 page verified at app/not-found.tsx",
  },
  {
    name: "Dependency audit",
    detail: "0 vulnerabilities found across package-lock.json",
  },
  {
    name: "Secrets scan",
    detail: "No API keys or tokens detected across 5 committable files",
  },
] as const;

const HERO_SPECS = [
  { label: "Single binary", value: "Built in Rust" },
  { label: "Built-in checks", value: "26 core + 73 services" },
  { label: "Platforms", value: "macOS & Linux" },
  { label: "Privacy", value: "100% local, no account" },
] as const;

const EXIT_CODES = [
  {
    code: "0",
    label: "Passed",
    meaning: "All selected checks passed, or --gate-changes detected no regressions.",
  },
  {
    code: "1",
    label: "Review required",
    meaning: "Warnings or unverified coverage found, with no error-severity failures.",
  },
  {
    code: "2",
    label: "Blockers found",
    meaning: "One or more error-severity failures, such as leaked secrets or broken TLS.",
  },
  {
    code: "64",
    label: "Invocation error",
    meaning: "Missing project path, invalid launchkit.yml, or unknown flag.",
  },
  {
    code: "130",
    label: "Cancelled",
    meaning: "Scan interrupted by Ctrl-C before completion.",
  },
] as const;

const FIRST_REVIEW_CMD = `cd your-app
launchkit review . --open

# Save the detected settings, then add your site URL
launchkit init`;

const CI_GATE_CMD = `# 1. Save a baseline on your default branch
launchkit review . --history-dir ./baseline

# 2. Fail pull requests only on new findings or lost coverage
launchkit review . \\
  --baseline ./baseline/run-*/scan.json \\
  --gate-changes \\
  --history-dir ./pr-report`;

const AGENT_SKILL_CMD = `# Install into the current repo, for Claude Code and other agents
launchkit skill

# Or install globally via skills
npx skills add afif1400/launchkit --skill launch-review`;

const SAMPLE_YAML = `projectName: storefront
stack: next
urls:
  production: https://store.example.com
services:
  stripe:
    declared: true
  sentry:
    declared: true
checks:
  envParity:
    enabled: true
    envFile: .env
    exampleFile: .env.example
  secrets:
    enabled: true
  security:
    enabled: true
  healthEndpoint:
    enabled: true
    path: /api/health
ignore:
  - llms_txt`;

const SOURCE_BUILD_CMD = `git clone https://github.com/afif1400/launchkit.git && cd launchkit
cargo build --release --locked
export PATH="$PWD/target/release:$PATH"`;

function HeroShowcase() {
  const [step, setStep] = useState<HeroStep>("scan");
  const { enabled: soundEnabled } = useSiteSound();

  const commandText =
    step === "scan"
      ? "launchkit review ."
      : step === "fix"
        ? "Fix findings yourself or ask your coding agent"
        : "launchkit review . --baseline run-1/scan.json --gate-changes";

  return (
    <div className="mt-12 overflow-hidden rounded-2xl border border-border bg-card shadow-xs sm:mt-14">
      {/* Interactive 3-step loop bar */}
      <div className="flex flex-col justify-between gap-3.5 border-b border-border bg-surface-2/45 px-5 py-3.5 lg:flex-row lg:items-center lg:px-6">
        <SegmentedControl
          size="sm"
          sound={soundEnabled}
          value={step}
          onValueChange={(next) => {
            if (next === "scan" || next === "fix" || next === "verify") setStep(next);
          }}
          aria-label="Preview Launchkit workflow steps"
        >
          <SegmentedControlItem value="scan">1. Scan locally</SegmentedControlItem>
          <SegmentedControlItem value="fix">2. Apply fixes</SegmentedControlItem>
          <SegmentedControlItem value="verify">3. Verify &amp; ship</SegmentedControlItem>
        </SegmentedControl>

        <div className="flex min-w-0 items-center gap-2 font-mono text-[13.5px] text-foreground">
          {step === "fix" ? (
            <FileDiff className="size-4 shrink-0 text-muted-foreground" aria-hidden="true" />
          ) : (
            <span className="select-none text-ink-3" aria-hidden="true">
              $
            </span>
          )}
          <span className="truncate">{commandText}</span>
        </div>
      </div>

      {/* Step 1: Scan results */}
      {step === "scan" ? (
        <ul className="divide-y divide-border bg-background/50">
          {HERO_SCAN_ROWS.map((row) => (
            <li
              key={row.name}
              className="flex flex-col justify-between gap-2 px-5 py-4 sm:flex-row sm:items-center sm:gap-6 sm:px-6"
            >
              <div className="flex min-w-0 items-start gap-3 sm:items-center">
                {row.status === "passed" ? (
                  <CheckCircle2
                    className="mt-0.5 size-[18px] shrink-0 text-success sm:mt-0"
                    aria-hidden="true"
                  />
                ) : row.status === "unverified" ? (
                  <CircleDashed
                    className="mt-0.5 size-[18px] shrink-0 text-sky sm:mt-0"
                    aria-hidden="true"
                  />
                ) : (
                  <AlertTriangle
                    className="mt-0.5 size-[18px] shrink-0 text-warning sm:mt-0"
                    aria-hidden="true"
                  />
                )}
                <div className="flex min-w-0 flex-col gap-0.5 sm:flex-row sm:items-baseline sm:gap-3">
                  <span className="shrink-0 text-[15px] font-medium text-foreground">
                    {row.name}
                  </span>
                  <span className="text-[14px] text-muted-foreground">{row.detail}</span>
                </div>
              </div>

              <span
                className={cn(
                  "w-fit shrink-0 rounded-full px-3 py-1 text-[12.5px] font-medium",
                  row.status === "passed" && "bg-success-soft text-success",
                  row.status === "warning" && "bg-warning-soft text-warning",
                  row.status === "unverified" && "bg-info-soft text-sky",
                )}
              >
                {row.badge}
              </span>
            </li>
          ))}
        </ul>
      ) : null}

      {/* Step 2: Concrete fixes */}
      {step === "fix" ? (
        <ul className="divide-y divide-border bg-background/50">
          {HERO_FIX_ROWS.map((row) => (
            <li
              key={row.file}
              className="flex flex-col justify-between gap-2 px-5 py-4 sm:flex-row sm:items-center sm:gap-6 sm:px-6"
            >
              <div className="flex min-w-0 flex-col gap-1 sm:flex-row sm:items-center sm:gap-4">
                <code className="w-fit shrink-0 rounded-md border border-border bg-card px-2.5 py-0.5 font-mono text-[13px] font-medium text-foreground">
                  {row.file}
                </code>
                <code
                  className={cn(
                    "truncate font-mono text-[13.5px]",
                    row.kind === "add" ? "text-success" : "text-destructive",
                  )}
                >
                  {row.change}
                </code>
              </div>
              <span className="shrink-0 text-[13.5px] text-muted-foreground">{row.note}</span>
            </li>
          ))}
          <li className="flex items-center justify-between gap-4 px-5 py-3.5 sm:px-6">
            <span className="text-[14px] text-muted-foreground">
              Four targeted fixes applied locally. Ready to re-verify against the baseline.
            </span>
            <Button
              variant="outline"
              size="sm"
              sound={soundEnabled}
              onClick={() => setStep("verify")}
              className="shrink-0"
            >
              Run verification
              <ArrowRight className="size-3.5" aria-hidden="true" />
            </Button>
          </li>
        </ul>
      ) : null}

      {/* Step 3: Verified clean */}
      {step === "verify" ? (
        <ul className="divide-y divide-border bg-background/50">
          {HERO_VERIFY_ROWS.map((row) => (
            <li
              key={row.name}
              className="flex flex-col justify-between gap-2 px-5 py-4 sm:flex-row sm:items-center sm:gap-6 sm:px-6"
            >
              <div className="flex min-w-0 items-start gap-3 sm:items-center">
                <CheckCircle2
                  className="mt-0.5 size-[18px] shrink-0 text-success sm:mt-0"
                  aria-hidden="true"
                />
                <div className="flex min-w-0 flex-col gap-0.5 sm:flex-row sm:items-baseline sm:gap-3">
                  <span className="shrink-0 text-[15px] font-medium text-foreground">
                    {row.name}
                  </span>
                  <span className="text-[14px] text-muted-foreground">{row.detail}</span>
                </div>
              </div>
              <span className="w-fit shrink-0 rounded-full bg-success-soft px-3 py-1 text-[12.5px] font-medium text-success">
                Passed
              </span>
            </li>
          ))}
        </ul>
      ) : null}

      {/* Bottom specs bar */}
      <dl className="grid grid-cols-2 divide-y divide-border border-t border-border bg-surface-2/30 sm:grid-cols-4 sm:divide-x sm:divide-y-0">
        {HERO_SPECS.map((spec) => (
          <div key={spec.label} className="px-5 py-4 sm:px-6">
            <dt className="text-[13px] text-ink-3">{spec.label}</dt>
            <dd className="mt-1 text-[15px] font-medium text-foreground">{spec.value}</dd>
          </div>
        ))}
      </dl>
    </div>
  );
}

export function HomePage() {
  const { enabled: soundEnabled } = useSiteSound();

  // Links such as /#film arrive before React has drawn the section they point to.
  useEffect(() => {
    document.getElementById(window.location.hash.slice(1))?.scrollIntoView({ behavior: "instant" });
  }, []);

  return (
    <div id="top" className="min-h-screen bg-background text-foreground">
      <SiteHeader />

      <main>
        {/* Hero */}
        <section className="pt-14 pb-16 sm:pt-20 sm:pb-24">
          <div className="site-wrap">
            <div className="mx-auto flex max-w-[56rem] flex-col items-center text-center">
              <h1 className="hero-headline text-foreground">
                Check your app before
                <br />
                <span className="text-muted-foreground">a stranger does.</span>
              </h1>

              <p className="mt-5 max-w-[52ch] text-pretty text-[16.5px] leading-[1.6] text-muted-foreground sm:text-[18px]">
                Launchkit scans your web app locally for leaked secrets, missing env vars, broken
                error pages, and misconfigured services — in one fast command.
              </p>

              <InstallBar className="mt-7 max-w-[55rem] text-left" />

              <div className="mt-5 flex flex-wrap items-center justify-center gap-3">
                <Button
                  variant="primary"
                  size="lg"
                  sound={soundEnabled}
                  render={<a href="#report" />}
                >
                  Inspect a live report
                  <ArrowRight className="size-4" aria-hidden="true" />
                </Button>
                <Button
                  variant="outline"
                  size="lg"
                  sound={soundEnabled}
                  render={<a href={REPO_URL} target="_blank" rel="noreferrer noopener" />}
                >
                  View on GitHub
                  <ArrowUpRight className="size-4" aria-hidden="true" />
                </Button>
              </div>
            </div>

            <HeroShowcase />
          </div>
        </section>

        <LaunchFilm />

        {/* Interactive Release Report */}
        <section
          id="report"
          aria-labelledby="report-heading"
          className="scroll-mt-20 border-t border-border py-18 sm:py-24"
        >
          <div className="site-wrap">
            <SectionHeading
              id="report-heading"
              title="Evidence beside every verdict."
              muted="Compare runs to prove the fix."
            >
              Switch between the initial scan and the follow-up run after fixing the issues. Expand
              any check to see exact files and next steps.
            </SectionHeading>

            <ReportWorkbench />
          </div>
        </section>

        {/* Bento: One scan, four ways to read it */}
        <BentoSection />

        {/* Interactive Check Catalog Explorer */}
        <div className="border-t border-border">
          <CatalogExplorer />
        </div>

        {/* Usage & Exit Codes */}
        <section
          id="use"
          aria-labelledby="use-heading"
          className="scroll-mt-20 border-t border-border py-18 sm:py-24"
        >
          <div className="site-wrap">
            <SectionHeading
              id="use-heading"
              title="Terminal, CI, or agent."
              muted="Start in sixty seconds."
            >
              Run one command locally, gate pull requests against a baseline report, or hand the
              skill to your coding agent.
            </SectionHeading>

            <Tabs defaultValue="review" variant="pill" sound={soundEnabled} className="gap-4">
              <TabsList>
                <TabsTab value="review">First review</TabsTab>
                <TabsTab value="ci">CI gating</TabsTab>
                <TabsTab value="skill">Agent skill</TabsTab>
                <TabsTab value="config">launchkit.yml</TabsTab>
              </TabsList>

              <TabsPanel value="review">
                <CodeCard label="First local review" copyValue={FIRST_REVIEW_CMD}>
                  <pre className="m-0 whitespace-pre">{FIRST_REVIEW_CMD}</pre>
                </CodeCard>
              </TabsPanel>

              <TabsPanel value="ci">
                <CodeCard label="GitHub Actions / CI change gate" copyValue={CI_GATE_CMD}>
                  <pre className="m-0 whitespace-pre">{CI_GATE_CMD}</pre>
                </CodeCard>
              </TabsPanel>

              <TabsPanel value="skill">
                <CodeCard label="Install the launch-review skill" copyValue={AGENT_SKILL_CMD}>
                  <pre className="m-0 whitespace-pre">{AGENT_SKILL_CMD}</pre>
                </CodeCard>
              </TabsPanel>

              <TabsPanel value="config">
                <CodeCard label="launchkit.yml" copyValue={SAMPLE_YAML}>
                  <pre className="m-0 whitespace-pre">{SAMPLE_YAML}</pre>
                </CodeCard>
              </TabsPanel>
            </Tabs>

            {/* Exit codes table */}
            <div className="mt-10 overflow-hidden rounded-2xl border border-border bg-card shadow-xs">
              <div className="border-b border-border bg-surface-2/45 px-5 py-3.5 sm:px-6">
                <h3 className="text-[14.5px] font-semibold tracking-[-0.015em] text-foreground">
                  Deterministic exit codes
                </h3>
              </div>
              <div className="divide-y divide-border bg-background/50">
                {EXIT_CODES.map((row) => (
                  <div
                    key={row.code}
                    className="grid grid-cols-1 gap-1.5 px-5 py-3.5 sm:grid-cols-[88px_170px_1fr] sm:items-center sm:gap-4 sm:px-6"
                  >
                    <code className="w-fit rounded-lg border border-border bg-card px-2.5 py-0.5 font-mono text-[13px] font-medium text-foreground">
                      exit {row.code}
                    </code>
                    <span className="text-[14.5px] font-medium text-foreground">{row.label}</span>
                    <span className="text-[14.5px] text-muted-foreground">{row.meaning}</span>
                  </div>
                ))}
              </div>
            </div>
          </div>
        </section>

        {/* Final Install CTA */}
        <section
          id="install"
          aria-labelledby="install-heading"
          className="scroll-mt-20 border-t border-border pt-18 sm:pt-24"
        >
          <div className="site-wrap">
            <div className="rounded-2xl border border-border bg-card p-6 shadow-xs sm:p-10 lg:p-12">
              <div className="max-w-[55rem]">
                <div className="flex items-center gap-2.5 text-[14px] font-medium text-muted-foreground">
                  <ShieldCheck className="size-4 text-success" aria-hidden="true" />
                  <span>macOS &amp; Linux · SHA-256 verified</span>
                </div>
                <h2
                  id="install-heading"
                  className="mt-3 text-balance font-sans text-[clamp(1.85rem,3.3vw,2.7rem)] leading-[1.08] font-semibold tracking-[-0.04em] text-foreground"
                >
                  Run your first review{" "}
                  <span className="text-muted-foreground">in under a minute.</span>
                </h2>
                <p className="mt-3 text-[15.5px] leading-[1.6] text-muted-foreground sm:text-[16px]">
                  Installs one single Rust binary to{" "}
                  <code className="font-mono text-[13.5px] text-foreground">~/.local/bin</code>.
                  Uninstall cleanly any time with{" "}
                  <code className="font-mono text-[13.5px] text-foreground">-s -- --uninstall</code>.
                </p>

                <Tabs defaultValue="curl" variant="pill" sound={soundEnabled} className="mt-7 gap-3.5">
                  <TabsList>
                    <TabsTab value="curl">Install with curl</TabsTab>
                    <TabsTab value="source">Build from source</TabsTab>
                  </TabsList>

                  <TabsPanel value="curl">
                    <InstallBar className="bg-background" />
                  </TabsPanel>

                  <TabsPanel value="source">
                    <CodeCard label="Build from source (Rust 1.87+)" copyValue={SOURCE_BUILD_CMD}>
                      <pre className="m-0 whitespace-pre">{SOURCE_BUILD_CMD}</pre>
                    </CodeCard>
                  </TabsPanel>
                </Tabs>
              </div>
            </div>
          </div>
        </section>
      </main>

      <SiteFooter />
    </div>
  );
}
