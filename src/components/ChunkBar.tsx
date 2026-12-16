import React from "react";
import type { ChunkProgress, DownloadStatus } from "../types";
import { formatBytes } from "../lib/format";

interface ChunkBarProps {
  chunks: ChunkProgress[];
  itemStatus: DownloadStatus | string;
  overallPercent: number;
  segmentLabel: string;
  segmented?: boolean;
}

export const ChunkBar: React.FC<ChunkBarProps> = ({
  chunks,
  itemStatus,
  overallPercent,
  segmentLabel,
  segmented = false,
}) => {
  // Fallback to single unified bar when server doesn't support range or yt-dlp streams without chunks
  if (!chunks || chunks.length === 0) {
    const fillClass =
      itemStatus === "completed"
        ? "seg-done"
        : itemStatus === "paused"
          ? "seg-paused"
          : itemStatus === "error"
            ? "seg-error"
            : "seg-active";
    return (
      <div className="chunk-bar-grid" aria-label={`Progress ${overallPercent.toFixed(1)}%`}>
        <div className="chunk-seg-track">
          <div
            className={`chunk-seg-fill ${fillClass}`}
            style={{ width: `${Math.min(100, Math.max(0, overallPercent))}%` }}
          />
        </div>
      </div>
    );
  }

  const orderedChunks = segmented
    ? chunks
    : [...chunks].sort((a, b) => a.start - b.start);

  return (
    <div
      className="chunk-bar-grid"
      role="progressbar"
      aria-valuenow={Math.round(overallPercent)}
      aria-valuemin={0}
      aria-valuemax={100}
    >
      {orderedChunks.map((chunk) => {
        const chunkLen = Math.max(1, chunk.end - chunk.start + 1);
        const pct = Math.min(100, Math.max(0, (chunk.downloaded / chunkLen) * 100));

        let fillClass = "seg-pending";
        if (itemStatus === "completed" || chunk.status === "done" || pct >= 99.95) {
          fillClass = "seg-done";
        } else if (itemStatus === "error" || chunk.status === "error") {
          fillClass = "seg-error";
        } else if (itemStatus === "paused") {
          fillClass = "seg-paused";
        } else if (chunk.status === "active" || pct > 0) {
          fillClass = "seg-active";
        }

        const tooltip = segmented
          ? `${segmentLabel} #${chunk.id + 1}: ${pct.toFixed(1)}% (${chunk.downloaded.toLocaleString()} / ${chunkLen.toLocaleString()})`
          : `${segmentLabel} #${chunk.id + 1}: ${pct.toFixed(1)}% (${formatBytes(
              chunk.downloaded
            )} / ${formatBytes(chunkLen)})`;

        return (
          <div
            key={chunk.id}
            className="chunk-seg-track"
            style={segmented ? undefined : { flexGrow: chunkLen, flexBasis: 0 }}
            title={tooltip}
          >
            <div
              className={`chunk-seg-fill ${fillClass}`}
              style={{ width: `${pct}%` }}
            />
          </div>
        );
      })}
    </div>
  );
};
