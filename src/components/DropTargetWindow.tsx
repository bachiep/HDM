import React, { useState } from "react";
import { Download } from "lucide-react";
import { isMediaPlatformUrl, isValidHttpUrl } from "../lib/format";
import { openConfirmWindow } from "../lib/tauri";

export const DropTargetWindow: React.FC = () => {
  const [hover, setHover] = useState(false);
  const [flash, setFlash] = useState(false);

  const handleDropUrl = async (raw: string) => {
    const lines = raw
      .split(/\r?\n/)
      .map((s) => s.trim())
      .filter((s) => isValidHttpUrl(s));
    if (lines.length === 0) return;
    setFlash(true);
    setTimeout(() => setFlash(false), 600);
    await openConfirmWindow({ url: lines[0], isMedia: isMediaPlatformUrl(lines[0]) });
  };

  return (
    <div
      className={`idm-drop-basket ${hover ? "hover" : ""} ${flash ? "flash" : ""}`}
      title="Drop any download URL here (HDM)"
      onDragOver={(e) => {
        e.preventDefault();
        setHover(true);
      }}
      onDragLeave={() => setHover(false)}
      onDrop={(e) => {
        e.preventDefault();
        setHover(false);
        const uri =
          e.dataTransfer.getData("text/uri-list") ||
          e.dataTransfer.getData("text/plain") ||
          "";
        void handleDropUrl(uri);
      }}
      onPaste={(e) => {
        const txt = e.clipboardData.getData("text/plain");
        if (txt) void handleDropUrl(txt);
      }}
      tabIndex={0}
    >
      <Download size={26} strokeWidth={2.2} />
      <span>HDM</span>
    </div>
  );
};
