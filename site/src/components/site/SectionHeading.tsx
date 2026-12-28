import type { ReactNode } from "react";
import { cn } from "@/lib/utils";

export function SectionHeading({
  id,
  title,
  muted,
  children,
  action,
  className,
}: {
  id?: string;
  title: ReactNode;
  muted?: ReactNode;
  children?: ReactNode;
  action?: ReactNode;
  className?: string;
}) {
  return (
    <div
      className={cn(
        "mb-10 flex flex-col justify-between gap-4 lg:mb-12 lg:flex-row lg:items-end lg:gap-12",
        className,
      )}
    >
      <div className="min-w-0 max-w-[40rem]">
        <h2
          id={id}
          className="text-balance font-sans text-[clamp(1.85rem,3.3vw,2.65rem)] leading-[1.08] font-semibold tracking-[-0.038em] text-foreground"
        >
          {title}
          {muted ? (
            <>
              {" "}
              <span className="text-muted-foreground">{muted}</span>
            </>
          ) : null}
        </h2>
      </div>
      {children || action ? (
        <div className="flex max-w-[44ch] flex-col items-start gap-4">
          {children ? (
            <p className="text-pretty text-[15.5px] leading-[1.6] text-muted-foreground sm:text-[16px]">
              {children}
            </p>
          ) : null}
          {action}
        </div>
      ) : null}
    </div>
  );
}
