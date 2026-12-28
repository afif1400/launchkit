export type CheckStatus = "failed" | "warning" | "unverified" | "skipped" | "passed";

export type SampleFinding = {
  id: string;
  title: string;
  status: CheckStatus;
  previous?: CheckStatus;
  message: string;
  evidence?: string;
  findingIds?: string[];
  suggestions?: string[];
};

export type SampleRun = {
  id: "first" | "fixed";
  label: string;
  command: string;
  project: string;
  verdict: string;
  exitCode: number;
  gateNote?: string;
  coreRan: number;
  coreTotal: number;
  counts: {
    failed: number;
    warning: number;
    unverified: number;
    skipped: number;
    passed: number;
  };
  changes: {
    id: string;
    title: string;
    from: CheckStatus;
    to: CheckStatus;
  }[];
  findings: SampleFinding[];
};

// Grounded in the real Launchkit scan recorded on the sample Next.js storefront app.
export const SAMPLE_RUNS: Record<"first" | "fixed", SampleRun> = {
  first: {
    id: "first",
    label: "Run 1 · First share",
    command: "launchkit review .",
    project: "storefront",
    verdict: "Review required",
    exitCode: 1,
    coreRan: 17,
    coreTotal: 26,
    counts: {
      failed: 0,
      warning: 12,
      unverified: 1,
      skipped: 1,
      passed: 6,
    },
    changes: [],
    findings: [
      {
        id: "env_parity",
        title: "Environment variables",
        status: "warning",
        message: "Missing in .env: STORE_REGION",
        findingIds: ["missing_value:STORE_REGION"],
        suggestions: ["Add STORE_REGION to .env"],
      },
      {
        id: "debug_statements",
        title: "Debug statements",
        status: "warning",
        message: "Found 1 debug statement(s). Scanned 2 source file(s)",
        suggestions: ["app/page.tsx:2 - console.log"],
      },
      {
        id: "error_pages",
        title: "Error pages (404, 500)",
        status: "warning",
        message: "No custom 404 page found",
        suggestions: ["Create app/not-found.tsx (App Router)"],
      },
      {
        id: "seo_meta",
        title: "SEO metadata",
        status: "warning",
        message: "Missing SEO metadata: title, description, og:title, og:description",
        suggestions: ["Add missing meta tags to app/layout.tsx"],
      },
      {
        id: "vulnerability",
        title: "Dependency vulnerabilities",
        status: "unverified",
        message:
          "Dependency audit scope: 1 project/ecosystem target(s); root: package.json has no lockfile; commit one so dependencies can be audited",
      },
      {
        id: "stripe",
        title: "Stripe",
        status: "passed",
        message:
          "Stripe integration found, STRIPE_SECRET_KEY documented in .env (no value set locally, so it is not verified)",
        evidence: "Evidence: key name documented · No site URL configured.",
      },
      {
        id: "secrets",
        title: "Secrets scan",
        status: "passed",
        message: "No secrets detected in committable files. Scanned 4 files",
      },
    ],
  },
  fixed: {
    id: "fixed",
    label: "Run 2 · After fix",
    command: "launchkit review . --baseline run-1/scan.json --gate-changes",
    project: "storefront",
    verdict: "Selected checks passed",
    exitCode: 0,
    gateNote: "CI gate passed · no new findings",
    coreRan: 18,
    coreTotal: 26,
    counts: {
      failed: 0,
      warning: 0,
      unverified: 0,
      skipped: 1,
      passed: 19,
    },
    changes: [
      { id: "env_parity", title: "Environment variables", from: "warning", to: "passed" },
      { id: "debug_statements", title: "Debug statements", from: "warning", to: "passed" },
      { id: "error_pages", title: "Error pages (404, 500)", from: "warning", to: "passed" },
      { id: "seo_meta", title: "SEO metadata", from: "warning", to: "passed" },
      { id: "vulnerability", title: "Dependency vulnerabilities", from: "unverified", to: "passed" },
    ],
    findings: [
      {
        id: "env_parity",
        title: "Environment variables",
        status: "passed",
        previous: "warning",
        message: "All .env.example keys present in .env",
      },
      {
        id: "debug_statements",
        title: "Debug statements",
        status: "passed",
        previous: "warning",
        message: "No debug statements found. Scanned 2 source file(s)",
      },
      {
        id: "error_pages",
        title: "Error pages (404, 500)",
        status: "passed",
        previous: "warning",
        message: "Custom 404 page found at app/not-found.tsx",
      },
      {
        id: "seo_meta",
        title: "SEO metadata",
        status: "passed",
        previous: "warning",
        message: "Title, description, og:title, and og:description configured in app/layout.tsx",
      },
      {
        id: "vulnerability",
        title: "Dependency vulnerabilities",
        status: "passed",
        previous: "unverified",
        message: "0 vulnerabilities found across 1 lockfile target (package-lock.json)",
      },
      {
        id: "stripe",
        title: "Stripe",
        status: "passed",
        message: "Stripe integration found, STRIPE_SECRET_KEY configured locally",
        evidence: "Evidence: value set locally · No site URL configured.",
      },
      {
        id: "secrets",
        title: "Secrets scan",
        status: "passed",
        message: "No secrets detected in committable files. Scanned 5 files",
      },
    ],
  },
};
