import {
  createContext,
  type ReactNode,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useState,
} from "react";
import { TooltipProvider } from "@/components/ui/tooltip";
import { SoundProvider } from "@/lib/sound";

export type ThemeChoice = "light" | "dark" | "system";
export type ResolvedTheme = "light" | "dark";

const THEME_KEY = "launchkit-theme";
const SOUND_KEY = "launchkit-sound";

type ThemeContextValue = {
  theme: ThemeChoice;
  resolvedTheme: ResolvedTheme;
  setTheme: (next: ThemeChoice) => void;
};

type SiteSoundContextValue = {
  enabled: boolean;
  setEnabled: (next: boolean) => void;
};

const ThemeContext = createContext<ThemeContextValue>({
  theme: "light",
  resolvedTheme: "light",
  setTheme: () => undefined,
});

const SiteSoundContext = createContext<SiteSoundContextValue>({
  enabled: true,
  setEnabled: () => undefined,
});

function resolveSystemTheme(): ResolvedTheme {
  if (typeof window === "undefined") return "light";
  return window.matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
}

function readStoredTheme(): ThemeChoice {
  if (typeof window === "undefined") return "light";
  try {
    const raw = window.localStorage.getItem(THEME_KEY);
    if (raw === "light" || raw === "dark" || raw === "system") return raw;
  } catch {
    // Ignore storage failures in restricted contexts.
  }
  return "light";
}

function applyThemeClass(resolved: ResolvedTheme) {
  if (typeof document === "undefined") return;
  const root = document.documentElement;
  root.classList.toggle("dark", resolved === "dark");
  root.style.colorScheme = resolved;
}

export function SiteProviders({ children }: { children: ReactNode }) {
  const [theme, setThemeState] = useState<ThemeChoice>(readStoredTheme);
  const [systemTheme, setSystemTheme] = useState<ResolvedTheme>(resolveSystemTheme);
  const [soundEnabled, setSoundEnabledState] = useState<boolean>(() => {
    if (typeof window === "undefined") return true;
    try {
      return window.localStorage.getItem(SOUND_KEY) !== "off";
    } catch {
      return true;
    }
  });

  useEffect(() => {
    const media = window.matchMedia("(prefers-color-scheme: dark)");
    const onChange = () => setSystemTheme(media.matches ? "dark" : "light");
    media.addEventListener("change", onChange);
    return () => media.removeEventListener("change", onChange);
  }, []);

  const resolvedTheme: ResolvedTheme = theme === "system" ? systemTheme : theme;

  useEffect(() => {
    applyThemeClass(resolvedTheme);
  }, [resolvedTheme]);

  const setTheme = useCallback(
    (next: ThemeChoice) => {
      const nextResolved: ResolvedTheme = next === "system" ? systemTheme : next;
      const reduced =
        typeof window !== "undefined" &&
        window.matchMedia("(prefers-reduced-motion: reduce)").matches;
      const doc = document as Document & {
        startViewTransition?: (cb: () => void) => void;
      };

      const commit = () => {
        setThemeState(next);
        applyThemeClass(nextResolved);
      };

      if (!reduced && typeof doc.startViewTransition === "function") {
        doc.startViewTransition(commit);
      } else {
        commit();
      }

      try {
        window.localStorage.setItem(THEME_KEY, next);
      } catch {
        // Ignore storage failures.
      }
    },
    [systemTheme],
  );

  const setSoundEnabled = useCallback((next: boolean) => {
    setSoundEnabledState(next);
    try {
      window.localStorage.setItem(SOUND_KEY, next ? "on" : "off");
    } catch {
      // Ignore storage failures.
    }
  }, []);

  const themeValue = useMemo(
    () => ({ theme, resolvedTheme, setTheme }),
    [theme, resolvedTheme, setTheme],
  );
  const soundValue = useMemo(
    () => ({ enabled: soundEnabled, setEnabled: setSoundEnabled }),
    [soundEnabled, setSoundEnabled],
  );

  return (
    <ThemeContext.Provider value={themeValue}>
      <SiteSoundContext.Provider value={soundValue}>
        <SoundProvider enabled={soundEnabled}>
          <TooltipProvider delay={260} closeDelay={80}>
            {children}
          </TooltipProvider>
        </SoundProvider>
      </SiteSoundContext.Provider>
    </ThemeContext.Provider>
  );
}

export function useSiteTheme() {
  return useContext(ThemeContext);
}

export function useSiteSound() {
  return useContext(SiteSoundContext);
}
