import React, { useMemo } from "react";
import { Activity } from "lucide-react";
import type { TranslationKey } from "../i18n";
import { formatSpeed } from "../lib/format";

interface SpeedGraphProps {
  /** Last 60 aggregate throughput samples in bytes/sec */
  history: number[];
  currentSpeed: number;
  activeThreads: number;
  speedLimitKbps: number;
  t: (key: TranslationKey) => string;
}

const VIEW_W = 600;
const VIEW_H = 62;
const PAD_Y = 5;

function buildSmoothPaths(samples: number[], maxVal: number): {
  linePath: string;
  areaPath: string;
} {
  const count = samples.length;
  if (count === 0) {
    return { linePath: "", areaPath: "" };
  }
  const safeMax = Math.max(maxVal, 1024 * 1024); // Minimum 1 MB/s scale floor
  const stepX = count > 1 ? VIEW_W / (count - 1) : VIEW_W;
  const usableH = VIEW_H - PAD_Y * 2;

  const points = samples.map((val, idx) => {
    const x = idx * stepX;
    const ratio = Math.min(1, Math.max(0, val / safeMax));
    const y = VIEW_H - PAD_Y - ratio * usableH;
    return { x, y };
  });

  if (points.length === 1) {
    const p = points[0];
    return {
      linePath: `M 0 ${p.y} L ${VIEW_W} ${p.y}`,
      areaPath: `M 0 ${VIEW_H} L 0 ${p.y} L ${VIEW_W} ${p.y} L ${VIEW_W} ${VIEW_H} Z`,
    };
  }

  let d = `M ${points[0].x.toFixed(1)} ${points[0].y.toFixed(1)}`;
  for (let i = 0; i < points.length - 1; i++) {
    const p0 = points[i];
    const p1 = points[i + 1];
    const midX = ((p0.x + p1.x) / 2).toFixed(1);
    d += ` C ${midX} ${p0.y.toFixed(1)}, ${midX} ${p1.y.toFixed(1)}, ${p1.x.toFixed(1)} ${p1.y.toFixed(1)}`;
  }

  const last = points[points.length - 1];
  const area = `${d} L ${last.x.toFixed(1)} ${VIEW_H} L ${points[0].x.toFixed(1)} ${VIEW_H} Z`;
  return { linePath: d, areaPath: area };
}

export const SpeedGraph: React.FC<SpeedGraphProps> = ({
  history,
  currentSpeed,
  activeThreads,
  speedLimitKbps,
  t,
}) => {
  const peakSpeed = useMemo(
    () => history.reduce((max, v) => (v > max ? v : max), currentSpeed),
    [history, currentSpeed]
  );

  const { linePath, areaPath } = useMemo(
    () => buildSmoothPaths(history, peakSpeed * 1.15),
    [history, peakSpeed]
  );

  return (
    <section className="speed-card" aria-label={t("throughputTitle")}>
      <div className="speed-card-header">
        <div className="speed-card-title">
          <Activity size={15} />
          <span>{t("throughputTitle")}</span>
        </div>

        <div className="speed-metrics">
          <div className="speed-metric">
            <span className="speed-metric-label">{t("currentSpeed")}</span>
            <span className="speed-metric-value accent tnum">
              {formatSpeed(currentSpeed)}
            </span>
          </div>
          <div className="speed-metric">
            <span className="speed-metric-label">{t("peakSpeed")}</span>
            <span className="speed-metric-value tnum">{formatSpeed(peakSpeed)}</span>
          </div>
          <div className="speed-metric">
            <span className="speed-metric-label">{t("activeThreads")}</span>
            <span className="speed-metric-value tnum">{activeThreads}</span>
          </div>
          <div className="speed-metric">
            <span className="speed-metric-label">{t("speedLimitActive")}</span>
            <span className="speed-metric-value tnum">
              {speedLimitKbps > 0
                ? formatSpeed(speedLimitKbps * 1024)
                : t("unlimited")}
            </span>
          </div>
        </div>
      </div>

      <svg
        className="speed-graph-svg"
        viewBox={`0 0 ${VIEW_W} ${VIEW_H}`}
        preserveAspectRatio="none"
        role="img"
        aria-label={`${t("currentSpeed")}: ${formatSpeed(currentSpeed)}`}
      >
        <defs>
          <linearGradient id="hdmSpeedAreaGrad" x1="0" y1="0" x2="0" y2="1">
            <stop offset="0%" stopColor="var(--accent)" stopOpacity="0.28" />
            <stop offset="100%" stopColor="var(--accent)" stopOpacity="0.01" />
          </linearGradient>
        </defs>

        {/* Subtle horizontal reference gridlines */}
        <line
          x1="0"
          y1={VIEW_H * 0.25}
          x2={VIEW_W}
          y2={VIEW_H * 0.25}
          stroke="var(--border-subtle)"
          strokeWidth="1"
          vectorEffect="non-scaling-stroke"
        />
        <line
          x1="0"
          y1={VIEW_H * 0.65}
          x2={VIEW_W}
          y2={VIEW_H * 0.65}
          stroke="var(--border-subtle)"
          strokeWidth="1"
          vectorEffect="non-scaling-stroke"
        />

        {areaPath && <path d={areaPath} fill="url(#hdmSpeedAreaGrad)" />}
        {linePath && (
          <path
            d={linePath}
            fill="none"
            stroke="var(--accent)"
            strokeWidth="2"
            strokeLinecap="round"
            vectorEffect="non-scaling-stroke"
          />
        )}
      </svg>
    </section>
  );
};
