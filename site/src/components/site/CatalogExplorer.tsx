import { Search } from "lucide-react";
import { useMemo, useState } from "react";
import { CopyBadge } from "@/components/micro/copy-badge";
import { SectionHeading } from "@/components/site/SectionHeading";
import { useSiteSound } from "@/components/site/SiteProviders";
import { Input, InputClear, InputGroup } from "@/components/ui/input";
import { Tabs, TabsList, TabsPanel, TabsTab } from "@/components/ui/tabs";
import { CORE_CHECKS, SERVICE_CHECKS } from "@/data/catalog";
import { SERVICE_LOGOS } from "@/data/service-logos";
import { cn } from "@/lib/utils";

export function CatalogExplorer() {
  const { enabled: soundEnabled } = useSiteSound();
  const [query, setQuery] = useState("");
  const [activeGroup, setActiveGroup] = useState<string>("All");
  const [tab, setTab] = useState<"core" | "services">("core");

  const coreGroups = useMemo(
    () => ["All", ...Array.from(new Set(CORE_CHECKS.map((c) => c.group)))],
    [],
  );
  const serviceGroups = useMemo(
    () => ["All", ...Array.from(new Set(SERVICE_CHECKS.map((s) => s.group)))],
    [],
  );

  const groups = tab === "core" ? coreGroups : serviceGroups;
  const q = query.trim().toLowerCase();

  const filteredCore = useMemo(
    () =>
      CORE_CHECKS.filter((item) => {
        if (activeGroup !== "All" && item.group !== activeGroup) return false;
        if (!q) return true;
        return (
          item.id.toLowerCase().includes(q) ||
          item.title.toLowerCase().includes(q) ||
          item.group.toLowerCase().includes(q) ||
          item.summary.toLowerCase().includes(q)
        );
      }),
    [activeGroup, q],
  );

  const filteredServices = useMemo(
    () =>
      SERVICE_CHECKS.filter((item) => {
        if (activeGroup !== "All" && item.group !== activeGroup) return false;
        if (!q) return true;
        return (
          item.id.toLowerCase().includes(q) ||
          item.name.toLowerCase().includes(q) ||
          item.group.toLowerCase().includes(q) ||
          item.description.toLowerCase().includes(q)
        );
      }),
    [activeGroup, q],
  );

  return (
    <section id="checks" aria-labelledby="checks-heading" className="scroll-mt-20 py-18 sm:py-24">
      <div className="site-wrap">
        <SectionHeading
          id="checks-heading"
          title="26 core checks."
          muted="73 service integrations."
        >
          Filter by category or search by name. Click any check ID to copy a scoped review command.
        </SectionHeading>

        <Tabs
          value={tab}
          variant="pill"
          sound={soundEnabled}
          onValueChange={(next) => {
            if (next === "core" || next === "services") {
              setTab(next);
              setActiveGroup("All");
            }
          }}
          className="gap-5"
        >
          <div className="space-y-4">
            <div className="flex flex-col justify-between gap-3.5 sm:flex-row sm:items-center">
              <TabsList>
                <TabsTab value="core">Core checks ({CORE_CHECKS.length})</TabsTab>
                <TabsTab value="services">Services ({SERVICE_CHECKS.length})</TabsTab>
              </TabsList>

              <div className="w-full sm:max-w-sm">
                <InputGroup size="md">
                  <Search className="size-4 shrink-0 text-ink-3" aria-hidden="true" />
                  <Input
                    value={query}
                    onValueChange={(val) => setQuery(val)}
                    placeholder={
                      tab === "core"
                        ? "Search checks (e.g. secrets, ssl)…"
                        : "Search services (e.g. stripe, sentry)…"
                    }
                    aria-label="Filter Launchkit checks"
                  />
                  {query ? <InputClear onClick={() => setQuery("")} /> : null}
                </InputGroup>
              </div>
            </div>

            {/* Group filter pills */}
            <div className="flex flex-wrap gap-2">
              {groups.map((group) => {
                const selected = activeGroup === group;
                return (
                  <button
                    key={group}
                    type="button"
                    onClick={() => setActiveGroup(group)}
                    className={cn(
                      "rounded-full border px-3.5 py-1.5 text-[13.5px] font-medium transition-colors",
                      selected
                        ? "border-foreground bg-foreground text-background shadow-xs"
                        : "border-border bg-card text-muted-foreground hover:border-border-strong hover:text-foreground",
                    )}
                  >
                    {group}
                  </button>
                );
              })}
            </div>
          </div>

          <TabsPanel value="core">
            {filteredCore.length === 0 ? (
              <div className="rounded-2xl border border-border bg-card px-5 py-12 text-center text-[15px] text-muted-foreground">
                No core checks match “{query}”.
              </div>
            ) : (
              <div className="grid grid-cols-1 gap-4 sm:grid-cols-2 lg:grid-cols-3">
                {filteredCore.map((item) => (
                  <div
                    key={item.id}
                    className="flex flex-col justify-between gap-4 rounded-2xl border border-border bg-card p-5 shadow-xs transition-colors hover:border-border-strong"
                  >
                    <div>
                      <h3 className="text-[16px] font-semibold tracking-[-0.02em] text-foreground">
                        {item.title}
                      </h3>
                      <p className="mt-2 text-[14.5px] leading-[1.6] text-muted-foreground">
                        {item.summary}
                      </p>
                    </div>

                    <div className="flex items-center justify-start pt-1">
                      <CopyBadge
                        value={`launchkit review . --only ${item.id}`}
                        label={item.id}
                        variant="subtle"
                        sound={soundEnabled}
                        className="h-8 px-3 text-[12.5px]"
                      />
                    </div>
                  </div>
                ))}
              </div>
            )}
          </TabsPanel>

          <TabsPanel value="services">
            {filteredServices.length === 0 ? (
              <div className="rounded-2xl border border-border bg-card px-5 py-12 text-center text-[15px] text-muted-foreground">
                No services match “{query}”.
              </div>
            ) : (
              <div className="grid grid-cols-1 gap-4 sm:grid-cols-2 lg:grid-cols-3">
                {filteredServices.map((svc) => {
                  const logo = SERVICE_LOGOS[svc.id];
                  return (
                    <div
                      key={svc.id}
                      className="flex flex-col justify-between gap-4 rounded-2xl border border-border bg-card p-5 shadow-xs transition-colors hover:border-border-strong"
                    >
                      <div>
                        <div className="flex items-center gap-3">
                          {logo ? (
                            <span className="inline-flex size-10 shrink-0 items-center justify-center rounded-xl border border-border bg-surface-2/70 p-2 dark:bg-surface-2">
                              <img
                                src={logo.src}
                                alt=""
                                width={24}
                                height={24}
                                loading="lazy"
                                decoding="async"
                                className={cn(
                                  "size-6 object-contain",
                                  logo.darkInvert && "dark:invert",
                                )}
                              />
                            </span>
                          ) : null}
                          <h3 className="text-[16px] font-semibold tracking-[-0.02em] text-foreground">
                            {svc.name}
                          </h3>
                        </div>
                        <p className="mt-3 text-[14.5px] leading-[1.6] text-muted-foreground">
                          {svc.description}
                        </p>
                      </div>

                      <div className="flex items-center justify-start pt-1">
                        <CopyBadge
                          value={`launchkit review . --only ${svc.id}`}
                          label={svc.id}
                          variant="subtle"
                          sound={soundEnabled}
                          className="h-8 px-3 text-[12.5px]"
                        />
                      </div>
                    </div>
                  );
                })}
              </div>
            )}
          </TabsPanel>
        </Tabs>
      </div>
    </section>
  );
}
