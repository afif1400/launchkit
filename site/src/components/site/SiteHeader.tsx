import { Menu as MenuIcon, Monitor, Moon, Sun, Volume2, VolumeX } from "lucide-react";
import { BrandMark, GithubMark } from "@/components/site/BrandMark";
import { type ThemeChoice, useSiteSound, useSiteTheme } from "@/components/site/SiteProviders";
import { Button } from "@/components/ui/button";
import {
  Menu,
  MenuContent,
  MenuItem,
  MenuItemIndicator,
  MenuRadioGroup,
  MenuRadioItem,
  MenuSeparator,
  MenuTrigger,
} from "@/components/ui/menu";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { useSound } from "@/lib/sound";
import { clickSound } from "@/lib/sounds/click";
import { cn } from "@/lib/utils";

const ICON_BTN =
  "inline-flex size-10 items-center justify-center rounded-full text-muted-foreground transition-colors hover:bg-surface-2 hover:text-foreground focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring data-[open]:bg-surface-2 data-[open]:text-foreground md:size-8";

const NAV_ITEMS = [
  { href: "#report", label: "Report" },
  { href: "#how", label: "How it works" },
  { href: "#checks", label: "Checks" },
  { href: "#use", label: "Usage" },
];

const THEME_OPTIONS: { value: ThemeChoice; label: string; icon: typeof Sun }[] = [
  { value: "light", label: "Light", icon: Sun },
  { value: "dark", label: "Dark", icon: Moon },
  { value: "system", label: "System", icon: Monitor },
];

const REPO_URL = "https://github.com/afif1400/launchkit";

export function SiteHeader() {
  const { theme, setTheme } = useSiteTheme();
  const { enabled: soundEnabled, setEnabled: setSoundEnabled } = useSiteSound();
  const playClick = useSound(clickSound, { enabled: true });

  const ThemeIcon = THEME_OPTIONS.find((item) => item.value === theme)?.icon ?? Sun;

  return (
    <header className="sticky top-0 z-40 border-b border-border/75 bg-background/80 backdrop-blur-xl backdrop-saturate-150">
      <div className="site-wrap flex h-15 items-center justify-between gap-3 md:h-16">
        <div className="flex min-w-0 items-center gap-6 lg:gap-8">
          <a
            href="#top"
            aria-label="Launchkit home"
            className="shrink-0 rounded-md text-[16px] focus-visible:outline-2 focus-visible:outline-offset-4 focus-visible:outline-ring"
          >
            <BrandMark />
          </a>

          <nav aria-label="Primary sections" className="hidden items-center gap-1 md:flex">
            {NAV_ITEMS.map((item) => (
              <a
                key={item.href}
                href={item.href}
                className="rounded-full px-3.5 py-1.5 text-[14px] font-medium text-muted-foreground transition-colors hover:text-foreground"
              >
                {item.label}
              </a>
            ))}
          </nav>
        </div>

        <div className="flex shrink-0 items-center gap-1 sm:gap-1.5">
          <Menu sound={soundEnabled}>
            <Tooltip>
              <TooltipTrigger
                render={
                  <MenuTrigger
                    render={
                      <button type="button" aria-label="Change color theme" className={ICON_BTN}>
                        <ThemeIcon aria-hidden="true" className="size-[16px]" />
                      </button>
                    }
                  />
                }
              />
              <TooltipContent side="bottom">Theme</TooltipContent>
            </Tooltip>
            <MenuContent align="end" className="min-w-36">
              <MenuRadioGroup
                value={theme}
                onValueChange={(next) => {
                  if (next === "dark" || next === "light" || next === "system") {
                    setTheme(next);
                  }
                }}
              >
                {THEME_OPTIONS.map(({ value, label, icon: Icon }) => (
                  <MenuRadioItem key={value} value={value}>
                    <MenuItemIndicator />
                    <Icon aria-hidden="true" className="size-3.5 text-muted-foreground" />
                    <span>{label}</span>
                  </MenuRadioItem>
                ))}
              </MenuRadioGroup>
            </MenuContent>
          </Menu>

          <Tooltip>
            <TooltipTrigger
              render={
                <button
                  type="button"
                  aria-label={soundEnabled ? "Mute UI sounds" : "Enable UI sounds"}
                  aria-pressed={soundEnabled}
                  onClick={() => {
                    const next = !soundEnabled;
                    setSoundEnabled(next);
                    if (next) playClick();
                  }}
                  className={ICON_BTN}
                >
                  {soundEnabled ? (
                    <Volume2 aria-hidden="true" className="size-[16px]" />
                  ) : (
                    <VolumeX aria-hidden="true" className="size-[16px] opacity-60" />
                  )}
                </button>
              }
            />
            <TooltipContent side="bottom">
              {soundEnabled ? "UI sounds on" : "UI sounds muted"}
            </TooltipContent>
          </Tooltip>

          <Tooltip>
            <TooltipTrigger
              render={
                <a
                  href={REPO_URL}
                  target="_blank"
                  rel="noreferrer noopener"
                  aria-label="Launchkit on GitHub"
                  className={cn(ICON_BTN, "hidden sm:inline-flex")}
                >
                  <GithubMark className="size-[16px]" />
                </a>
              }
            />
            <TooltipContent side="bottom">GitHub</TooltipContent>
          </Tooltip>

          <Button
            variant="primary"
            size="sm"
            sound={soundEnabled}
            className="ml-0.5 h-9 px-4 text-[13.5px] md:ml-1 md:h-8.5"
            render={<a href="#install" />}
          >
            Install
          </Button>

          <div className="md:hidden">
            <Menu sound={soundEnabled}>
              <MenuTrigger
                render={
                  <button type="button" aria-label="Open navigation menu" className={ICON_BTN}>
                    <MenuIcon aria-hidden="true" className="size-[17px]" />
                  </button>
                }
              />
              <MenuContent align="end" className="min-w-44">
                {NAV_ITEMS.map((item) => (
                  <MenuItem
                    key={item.href}
                    onSelect={() => {
                      window.location.href = item.href;
                    }}
                  >
                    {item.label}
                  </MenuItem>
                ))}
                <MenuSeparator />
                <MenuItem
                  onSelect={() => {
                    window.open(REPO_URL, "_blank", "noopener,noreferrer");
                  }}
                >
                  GitHub
                </MenuItem>
              </MenuContent>
            </Menu>
          </div>
        </div>
      </div>
    </header>
  );
}
