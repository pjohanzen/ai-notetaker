import { useEffect, useRef } from "react";
import { subscribeAudioLevel } from "../lib/levelBus";

interface LevelMetersProps {
  active: boolean;
}

/**
 * Displays live mic (`me`) and system audio (`others`) peak meters.
 * Updates DOM transforms directly through refs so 12.5 Hz audio-level events
 * never trigger a React re-render.
 */
export function LevelMeters({ active }: LevelMetersProps) {
  const micBarRef = useRef<HTMLDivElement>(null);
  const sysBarRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const resetBars = () => {
      if (micBarRef.current) micBarRef.current.style.transform = "scaleX(0)";
      if (sysBarRef.current) sysBarRef.current.style.transform = "scaleX(0)";
    };

    if (!active) {
      resetBars();
      return;
    }

    const unsubscribe = subscribeAudioLevel((event) => {
      const mic = Math.max(0, Math.min(1, event.mic_peak));
      const sys = Math.max(0, Math.min(1, event.system_peak));
      if (micBarRef.current) {
        micBarRef.current.style.transform = `scaleX(${mic.toFixed(3)})`;
      }
      if (sysBarRef.current) {
        sysBarRef.current.style.transform = `scaleX(${sys.toFixed(3)})`;
      }
    });

    return () => {
      unsubscribe();
      resetBars();
    };
  }, [active]);

  return (
    <div
      className="flex items-center gap-3 text-xs text-muted select-none"
      aria-label="Audio input levels"
    >
      <div className="flex items-center gap-1.5">
        <span>Mic</span>
        <div
          className="h-1.5 w-12 overflow-hidden rounded-control bg-line"
          role="meter"
          aria-label="Microphone level"
          aria-valuemin={0}
          aria-valuemax={100}
        >
          <div
            ref={micBarRef}
            data-testid="meter-mic"
            className="h-full w-full origin-left bg-me"
            style={{ transform: "scaleX(0)" }}
          />
        </div>
      </div>

      <div className="flex items-center gap-1.5">
        <span>System</span>
        <div
          className="h-1.5 w-12 overflow-hidden rounded-control bg-line"
          role="meter"
          aria-label="System audio level"
          aria-valuemin={0}
          aria-valuemax={100}
        >
          <div
            ref={sysBarRef}
            data-testid="meter-system"
            className="h-full w-full origin-left bg-others"
            style={{ transform: "scaleX(0)" }}
          />
        </div>
      </div>
    </div>
  );
}
