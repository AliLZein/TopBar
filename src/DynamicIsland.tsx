import React, { useEffect, useRef, useState } from "react";
import "./DynamicIsland.css";

type Telemetry = {
  title: string;
  artist: string;
  cpu: number;
  playing: boolean;
};

export function DynamicIsland({
  telemetry,
}: {
  telemetry: Telemetry;
}) {
  const [expanded, setExpanded] = useState(false);
  const islandRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") setExpanded(false);
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);

  return (
    <div className="island-stage" aria-label="Top bar overlay">
      <div
        ref={islandRef}
        className={`island ${expanded ? "is-expanded" : ""}`}
        onMouseEnter={() => setExpanded(true)}
        onMouseLeave={() => setExpanded(false)}
        role="region"
      >
        <div className="island-compact">
          <span className={`pulse-dot ${telemetry.playing ? "active" : ""}`} />
          <span className="island-title">{telemetry.title || "Idle"}</span>
          <span className="island-cpu">{Math.round(telemetry.cpu)}%</span>
        </div>

        <div className="island-drawer">
          <div className="island-artist">{telemetry.artist || "No active media"}</div>
          <div className="island-bars" aria-hidden="true">
            <span />
            <span />
            <span />
            <span />
            <span />
          </div>
        </div>
      </div>
    </div>
  );
}
