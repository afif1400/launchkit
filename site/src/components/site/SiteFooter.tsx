import { BrandMark, GithubMark } from "@/components/site/BrandMark";

const LINKS = [
  { href: "https://github.com/afif1400/launchkit", label: "GitHub" },
  { href: "https://github.com/afif1400/launchkit/blob/master/README.md", label: "README" },
  { href: "https://github.com/afif1400/launchkit/blob/master/CONTRIBUTING.md", label: "Contributing" },
  { href: "https://github.com/afif1400/launchkit/blob/master/SECURITY.md", label: "Security" },
  { href: "https://github.com/afif1400/launchkit/blob/master/LICENSE", label: "MIT License" },
  { href: "https://afifish.dev", label: "afifish.dev" },
];

export function SiteFooter() {
  return (
    <footer className="mt-20 border-t border-border sm:mt-24">
      <div className="site-wrap py-10 sm:py-12">
        <div className="flex flex-col justify-between gap-6 sm:flex-row sm:items-center">
          <a href="#top" aria-label="Launchkit top" className="w-fit text-[15.5px]">
            <BrandMark />
          </a>

          <nav aria-label="Footer links" className="flex flex-wrap items-center gap-x-6 gap-y-2.5">
            {LINKS.map((item) => (
              <a
                key={item.label}
                href={item.href}
                target="_blank"
                rel="noreferrer noopener"
                className="text-[14px] text-muted-foreground transition-colors hover:text-foreground"
              >
                {item.label}
              </a>
            ))}
          </nav>
        </div>

        <div className="mt-8 flex flex-col justify-between gap-2 border-t border-border pt-6 text-[13.5px] text-ink-3 sm:flex-row sm:items-center">
          <p>Local launch-readiness reviews for web apps and coding agents.</p>
          <p className="inline-flex items-center gap-2">
            <span>Built with Rust and Fader UI.</span>
            <a
              href="https://github.com/afif1400/launchkit"
              target="_blank"
              rel="noreferrer noopener"
              aria-label="Launchkit repository on GitHub"
              className="inline-flex text-ink-3 transition-colors hover:text-foreground"
            >
              <GithubMark className="size-4" />
            </a>
          </p>
        </div>
      </div>
    </footer>
  );
}
