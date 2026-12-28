import type { ReactNode } from "react";
import { CopyButton } from "@/components/micro/copy-button";
import { useSiteSound } from "@/components/site/SiteProviders";
import { cn } from "@/lib/utils";

export function CodeCard({
  label,
  meta,
  copyValue,
  children,
  className,
}: {
  label: string;
  meta?: ReactNode;
  copyValue?: string;
  children: ReactNode;
  className?: string;
}) {
  const { enabled: soundEnabled } = useSiteSound();

  return (
    <div
      className={cn(
        "overflow-hidden rounded-2xl border border-border bg-card shadow-xs",
        className,
      )}
    >
      <div className="flex items-center justify-between gap-3 border-b border-border bg-surface-2/45 px-4 py-2.5 sm:px-5">
        <span className="text-[13.5px] font-medium text-muted-foreground">{label}</span>
        <div className="flex items-center gap-2">
          {meta}
          {copyValue ? (
            <CopyButton
              value={copyValue}
              variant="ghost"
              size="sm"
              sound={soundEnabled}
              aria-label={`Copy ${label}`}
              className="h-8 rounded-lg px-2.5 text-[13px] text-muted-foreground hover:text-foreground"
            >
              Copy
            </CopyButton>
          ) : null}
        </div>
      </div>
      <div className="overflow-x-auto bg-card px-4 py-4 font-mono text-[13.5px] leading-[1.75] text-foreground sm:px-6 sm:py-5">
        {children}
      </div>
    </div>
  );
}
