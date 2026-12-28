import { Play } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { SectionHeading } from "@/components/site/SectionHeading";
import { Button } from "@/components/ui/button";

const CREDIT_LINK =
  "underline decoration-border-strong underline-offset-3 transition-colors hover:text-foreground";

export function LaunchFilm() {
  const video = useRef<HTMLVideoElement>(null);
  const [started, setStarted] = useState(false);

  const play = () => {
    setStarted(true);
    void video.current?.play();
  };

  // The play button is gone once the film starts, so hand its focus to the player.
  useEffect(() => {
    if (started) video.current?.focus({ preventScroll: true });
  }, [started]);

  return (
    <section
      id="film"
      aria-labelledby="film-heading"
      className="scroll-mt-20 border-t border-border py-18 sm:py-24"
    >
      <div className="site-wrap">
        <SectionHeading
          id="film-heading"
          title="Strangers find your key."
          muted="Launchkit finds it first."
        >
          Launch day in 34 seconds: what goes wrong when you skip the check, and what one command
          changes.
        </SectionHeading>

        <div className="relative overflow-hidden rounded-2xl border border-border bg-white shadow-xs">
          {/* The film has no speech; the heading and label carry its story. */}
          <video
            ref={video}
            className="block aspect-video w-full cursor-pointer"
            src="/assets/launch-film.mp4"
            poster="/assets/launch-film-poster.jpg"
            width={1280}
            height={720}
            preload="none"
            playsInline
            controls={started}
            onClick={started ? undefined : play}
            aria-label="Launchkit film: strangers find a leaked Stripe key, time rewinds, and Launchkit finds it before launch"
          />
          {started ? null : (
            <div className="pointer-events-none absolute inset-x-0 bottom-[6%] flex justify-center sm:bottom-[13%]">
              {/* The still is white in both themes, so the button stays dark in both. */}
              <Button
                size="lg"
                onClick={play}
                className="pointer-events-auto rounded-full bg-[#09090b] text-white hover:bg-[#27272a] focus-visible:outline-[#09090b] max-sm:h-9 max-sm:px-4"
              >
                <Play className="size-4 fill-current" aria-hidden="true" />
                Watch the film
                <span className="font-mono text-xs opacity-65">0:34</span>
              </Button>
            </div>
          )}
        </div>

        <p className="mt-3.5 text-[13px] text-ink-3">
          Music:{" "}
          <a
            href="https://freesound.org/s/556462/"
            target="_blank"
            rel="noreferrer noopener"
            className={CREDIT_LINK}
          >
            “Future Bass 120bpm” by Johnnie_Holiday
          </a>
          ,{" "}
          <a
            href="https://creativecommons.org/licenses/by/4.0/"
            target="_blank"
            rel="noreferrer noopener"
            className={CREDIT_LINK}
          >
            CC BY 4.0
          </a>
          , edited.
        </p>
      </div>
    </section>
  );
}
