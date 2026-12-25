import { CopyButton } from "@/components/micro/copy-button";
import { useSiteSound } from "@/components/site/SiteProviders";
import { cn } from "@/lib/utils";

export const INSTALL_COMMAND =
  "curl -fsSL https://raw.githubusercontent.com/afif1400/launchkit/master/install.sh | bash";

export function InstallBar({ className }: { className?: string }) {
  const { enabled: soundEnabled } = useSiteSound();

  return (
    <div
      title={INSTALL_COMMAND}
      className={cn(
        "flex w-full min-w-0 flex-col gap-2.5 rounded-xl border border-border bg-card p-3 font-mono text-[12.5px] leading-[1.6] shadow-xs sm:flex-row sm:items-center sm:justify-between sm:gap-3 sm:py-2 sm:pr-2 sm:pl-4 sm:text-[13px]",
        className,
      )}
    >
      <div className="flex min-w-0 flex-1 items-center gap-2.5 overflow-x-auto scrollbar-hide">
        <span aria-hidden="true" className="shrink-0 select-none text-ink-3">
          $
        </span>
        <code className="min-w-0 break-all text-foreground sm:break-normal sm:whitespace-nowrap">
          {INSTALL_COMMAND}
        </code>
      </div>

      <CopyButton
        value={INSTALL_COMMAND}
        variant="outline"
        size="sm"
        sound={soundEnabled}
        aria-label="Copy install command"
        className="h-8.5 w-full shrink-0 rounded-lg border-border bg-background px-3.5 text-[13px] hover:bg-surface-2 sm:w-auto"
      >
        Copy
      </CopyButton>
    </div>
  );
}
