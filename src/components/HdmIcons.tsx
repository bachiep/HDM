import React, { useEffect, useId, useState } from "react";
import type { DownloadCategory } from "../types";
import { getFileIcon, isTauriRuntime } from "../lib/tauri";

// ============================================================================
// 1. Native Windows 11 Shell File Icon Loader + Deduplicated Cache
// ============================================================================

const iconCache = new Map<string, string | null>();
const inflightCache = new Map<string, Promise<string | null>>();

function extractLowerExt(name: string): string {
  const clean = name.trim();
  const leaf = clean.split(/[\\/]/).pop() ?? clean;
  const dot = leaf.lastIndexOf(".");
  if (dot <= 0 || dot >= leaf.length - 1) return "";
  const ext = leaf.slice(dot).toLowerCase();
  return /^\.[a-z0-9_-]{1,16}$/.test(ext) ? ext : "";
}

function isPerFileIconExt(ext: string): boolean {
  return ext === ".exe" || ext === ".ico" || ext === ".lnk" || ext === ".scr";
}

function computeIconLookupKey(
  filename: string,
  savePath: string | null | undefined,
  completed: boolean,
  category: DownloadCategory
): { key: string; canQueryOs: boolean } {
  const sp = (savePath ?? "").trim();
  const spExt = sp ? extractLowerExt(sp) : "";
  if (completed && sp && isPerFileIconExt(spExt)) {
    return { key: `disk:${sp.toLowerCase()}`, canQueryOs: true };
  }
  const ext = extractLowerExt(filename) || spExt;
  if (ext) {
    return { key: `ext:${ext}`, canQueryOs: true };
  }
  return { key: `cat:${category}`, canQueryOs: false };
}

function fetchNativeIconCached(
  key: string,
  filename: string,
  savePath: string | null | undefined,
  completed: boolean
): Promise<string | null> {
  if (iconCache.has(key)) {
    return Promise.resolve(iconCache.get(key) ?? null);
  }
  const existing = inflightCache.get(key);
  if (existing) return existing;

  const promise = getFileIcon(filename, savePath, completed)
    .then((uri) => {
      iconCache.set(key, uri ?? null);
      inflightCache.delete(key);
      return uri ?? null;
    })
    .catch(() => {
      iconCache.set(key, null);
      inflightCache.delete(key);
      return null;
    });

  inflightCache.set(key, promise);
  return promise;
}

// ============================================================================
// 2. Bespoke Windows 11 Fluent Multi-Gradient File-Type SVG Icons
// ============================================================================

type FileVisualKind =
  | "archive"
  | "disc"
  | "apk"
  | "program"
  | "video"
  | "audio"
  | "pdf"
  | "word"
  | "excel"
  | "ppt"
  | "doc"
  | "other";

function resolveFileVisualKind(filename: string, category: DownloadCategory): FileVisualKind {
  const ext = extractLowerExt(filename);
  if (ext === ".iso" || ext === ".img" || ext === ".dmg" || ext === ".vhd" || ext === ".vhdx") {
    return "disc";
  }
  if (ext === ".apk" || ext === ".xapk" || ext === ".apks") {
    return "apk";
  }
  if (ext === ".pdf") return "pdf";
  if (ext === ".doc" || ext === ".docx" || ext === ".rtf" || ext === ".odt") return "word";
  if (ext === ".xls" || ext === ".xlsx" || ext === ".csv" || ext === ".ods") return "excel";
  if (ext === ".ppt" || ext === ".pptx" || ext === ".odp") return "ppt";
  if (
    ext === ".zip" ||
    ext === ".rar" ||
    ext === ".7z" ||
    ext === ".tar" ||
    ext === ".gz" ||
    ext === ".bz2" ||
    ext === ".xz"
  ) {
    return "archive";
  }
  if (ext === ".exe" || ext === ".msi" || ext === ".msix" || ext === ".deb" || ext === ".rpm") {
    return "program";
  }
  if (
    ext === ".mp4" ||
    ext === ".mkv" ||
    ext === ".webm" ||
    ext === ".avi" ||
    ext === ".mov" ||
    ext === ".m3u8" ||
    ext === ".ts" ||
    ext === ".flv"
  ) {
    return "video";
  }
  if (
    ext === ".mp3" ||
    ext === ".flac" ||
    ext === ".wav" ||
    ext === ".m4a" ||
    ext === ".aac" ||
    ext === ".ogg" ||
    ext === ".opus"
  ) {
    return "audio";
  }
  if (ext === ".txt" || ext === ".md" || ext === ".epub" || ext === ".json" || ext === ".xml") {
    return "doc";
  }

  switch (category) {
    case "Archives":
      return "archive";
    case "Programs":
      return "program";
    case "Videos":
      return "video";
    case "Audio":
      return "audio";
    case "Documents":
      return "doc";
    default:
      return "other";
  }
}

function useSafeSvgId(prefix: string): string {
  const raw = useId();
  return `${prefix}-${raw.replace(/[^a-zA-Z0-9_-]/g, "")}`;
}

export const FluentFileSvg: React.FC<{
  filename: string;
  category: DownloadCategory;
  size?: number;
}> = ({ filename, category, size = 20 }) => {
  const uid = useSafeSvgId("fl");
  const kind = resolveFileVisualKind(filename, category);

  switch (kind) {
    case "archive":
      return (
        <svg
          width={size}
          height={size}
          viewBox="0 0 24 24"
          fill="none"
          className="idm-fluent-file-svg"
          aria-hidden="true"
        >
          <defs>
            <linearGradient id={`${uid}-b`} x1="2" y1="4" x2="22" y2="21" gradientUnits="userSpaceOnUse">
              <stop offset="0%" stopColor="#F59E0B" />
              <stop offset="100%" stopColor="#B45309" />
            </linearGradient>
            <linearGradient id={`${uid}-f`} x1="2" y1="8" x2="22" y2="21" gradientUnits="userSpaceOnUse">
              <stop offset="0%" stopColor="#FDE68A" />
              <stop offset="55%" stopColor="#FBBF24" />
              <stop offset="100%" stopColor="#D97706" />
            </linearGradient>
          </defs>
          <path
            d="M2.5 6.2C2.5 5 3.4 4 4.6 4H9.1C9.7 4 10.3 4.3 10.7 4.8L12 6.4H19.4C20.6 6.4 21.5 7.3 21.5 8.5V18.3C21.5 19.5 20.6 20.4 19.4 20.4H4.6C3.4 20.4 2.5 19.5 2.5 18.3V6.2Z"
            fill={`url(#${uid}-b)`}
          />
          <rect x="2.5" y="7.8" width="19" height="12.6" rx="2.2" fill={`url(#${uid}-f)`} />
          <path d="M4.6 8.3H19.4" stroke="#FEF3C7" strokeOpacity="0.85" strokeWidth="0.9" strokeLinecap="round" />
          {/* Metallic zipper strip */}
          <rect x="10.4" y="7.8" width="3.2" height="12.6" fill="#475569" fillOpacity="0.85" />
          <rect x="11.1" y="9" width="1" height="1.2" rx="0.3" fill="#F8FAFC" />
          <rect x="12.1" y="10.4" width="1" height="1.2" rx="0.3" fill="#E2E8F0" />
          <rect x="11.1" y="11.8" width="1" height="1.2" rx="0.3" fill="#F8FAFC" />
          <rect x="12.1" y="13.2" width="1" height="1.2" rx="0.3" fill="#E2E8F0" />
          <rect x="10.2" y="14.9" width="3.6" height="3.2" rx="0.9" fill="#F1F5F9" stroke="#334155" strokeWidth="0.8" />
          <circle cx="12" cy="16.5" r="0.65" fill="#475569" />
        </svg>
      );

    case "disc":
      return (
        <svg width={size} height={size} viewBox="0 0 24 24" fill="none" className="idm-fluent-file-svg" aria-hidden="true">
          <defs>
            <linearGradient id={`${uid}-d`} x1="3" y1="3" x2="21" y2="21" gradientUnits="userSpaceOnUse">
              <stop offset="0%" stopColor="#E0F2FE" />
              <stop offset="48%" stopColor="#94A3B8" />
              <stop offset="100%" stopColor="#38BDF8" />
            </linearGradient>
          </defs>
          <circle cx="12" cy="12" r="9.5" fill={`url(#${uid}-d)`} stroke="#64748B" strokeWidth="0.8" />
          <path d="M12 2.7A9.3 9.3 0 0 1 20.4 8L14.8 10.6A3.2 3.2 0 0 0 12 8.8V2.7Z" fill="#FFFFFF" fillOpacity="0.48" />
          <path d="M12 21.3A9.3 9.3 0 0 1 3.6 16L9.2 13.4A3.2 3.2 0 0 0 12 15.2V21.3Z" fill="#0EA5E9" fillOpacity="0.28" />
          <circle cx="12" cy="12" r="3.4" fill="#F8FAFC" stroke="#64748B" strokeWidth="0.8" />
          <circle cx="12" cy="12" r="1.4" fill="#475569" />
        </svg>
      );

    case "apk":
      return (
        <svg width={size} height={size} viewBox="0 0 24 24" fill="none" className="idm-fluent-file-svg" aria-hidden="true">
          <defs>
            <linearGradient id={`${uid}-a`} x1="3" y1="2" x2="21" y2="22" gradientUnits="userSpaceOnUse">
              <stop offset="0%" stopColor="#34D399" />
              <stop offset="100%" stopColor="#059669" />
            </linearGradient>
          </defs>
          <rect x="3" y="2.5" width="18" height="19" rx="4" fill={`url(#${uid}-a)`} />
          <path d="M9 7.8L7.6 5.6M15 7.8L16.4 5.6" stroke="#FFFFFF" strokeWidth="1.4" strokeLinecap="round" />
          <path d="M7 14.5C7 10.8 9.2 8.5 12 8.5C14.8 8.5 17 10.8 17 14.5V16.8C17 17.5 16.4 18 15.7 18H8.3C7.6 18 7 17.5 7 16.8V14.5Z" fill="#FFFFFF" fillOpacity="0.95" />
          <circle cx="10.1" cy="12.4" r="0.95" fill="#059669" />
          <circle cx="13.9" cy="12.4" r="0.95" fill="#059669" />
        </svg>
      );

    case "program":
      return (
        <svg width={size} height={size} viewBox="0 0 24 24" fill="none" className="idm-fluent-file-svg" aria-hidden="true">
          <defs>
            <linearGradient id={`${uid}-w`} x1="2" y1="3" x2="22" y2="20" gradientUnits="userSpaceOnUse">
              <stop offset="0%" stopColor="#FFFFFF" />
              <stop offset="100%" stopColor="#DBEAFE" />
            </linearGradient>
            <linearGradient id={`${uid}-t`} x1="2" y1="3" x2="22" y2="8" gradientUnits="userSpaceOnUse">
              <stop offset="0%" stopColor="#3B82F6" />
              <stop offset="100%" stopColor="#1D4ED8" />
            </linearGradient>
            <linearGradient id={`${uid}-g`} x1="12" y1="12" x2="22" y2="22" gradientUnits="userSpaceOnUse">
              <stop offset="0%" stopColor="#34D399" />
              <stop offset="100%" stopColor="#059669" />
            </linearGradient>
          </defs>
          <rect x="2.2" y="3.2" width="18.6" height="15.8" rx="2.6" fill={`url(#${uid}-w)`} stroke="#93C5FD" strokeWidth="0.9" />
          <path d="M2.2 5.8C2.2 4.36 3.36 3.2 4.8 3.2H18.2C19.64 3.2 20.8 4.36 20.8 5.8V7.8H2.2V5.8Z" fill={`url(#${uid}-t)`} />
          <circle cx="5" cy="5.5" r="0.85" fill="#93C5FD" />
          <circle cx="7.6" cy="5.5" r="0.85" fill="#BFDBFE" />
          <rect x="4.8" y="10.2" width="6.5" height="2" rx="1" fill="#60A5FA" fillOpacity="0.65" />
          <rect x="4.8" y="13.5" width="4.8" height="2" rx="1" fill="#93C5FD" fillOpacity="0.7" />
          {/* Emerald installer badge */}
          <circle cx="17.4" cy="16.8" r="4.6" fill={`url(#${uid}-g)`} stroke="#FFFFFF" strokeWidth="1.2" />
          <path d="M17.4 14.6V18.4M15.7 17L17.4 18.8L19.1 17" stroke="#FFFFFF" strokeWidth="1.4" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      );

    case "video":
      return (
        <svg width={size} height={size} viewBox="0 0 24 24" fill="none" className="idm-fluent-file-svg" aria-hidden="true">
          <defs>
            <linearGradient id={`${uid}-v`} x1="2" y1="3" x2="22" y2="21" gradientUnits="userSpaceOnUse">
              <stop offset="0%" stopColor="#8B5CF6" />
              <stop offset="55%" stopColor="#6366F1" />
              <stop offset="100%" stopColor="#4338CA" />
            </linearGradient>
          </defs>
          <rect x="2.2" y="3.6" width="19.6" height="16.8" rx="3.2" fill={`url(#${uid}-v)`} />
          <path d="M2.2 6.8C2.2 5.03 3.63 3.6 5.4 3.6H18.6C20.37 3.6 21.8 5.03 21.8 6.8V7.8H2.2V6.8Z" fill="#FFFFFF" fillOpacity="0.18" />
          <path d="M6.4 3.6L8.2 7.8M11.1 3.6L12.9 7.8M15.8 3.6L17.6 7.8" stroke="#FFFFFF" strokeOpacity="0.55" strokeWidth="1.3" />
          <path d="M10.1 10.6C10.1 10 10.75 9.64 11.27 9.95L15.8 12.65C16.3 12.95 16.3 13.68 15.8 13.98L11.27 16.68C10.75 16.99 10.1 16.63 10.1 16.03V10.6Z" fill="#FFFFFF" />
        </svg>
      );

    case "audio":
      return (
        <svg width={size} height={size} viewBox="0 0 24 24" fill="none" className="idm-fluent-file-svg" aria-hidden="true">
          <defs>
            <linearGradient id={`${uid}-m`} x1="2" y1="2" x2="22" y2="22" gradientUnits="userSpaceOnUse">
              <stop offset="0%" stopColor="#FB7185" />
              <stop offset="55%" stopColor="#EC4899" />
              <stop offset="100%" stopColor="#9333EA" />
            </linearGradient>
          </defs>
          <rect x="2.5" y="2.5" width="19" height="19" rx="4.5" fill={`url(#${uid}-m)`} />
          <path
            d="M15.8 7.1L10.3 8.5V15.4C9.9 15.2 9.45 15.1 8.95 15.1C7.65 15.1 6.6 16.05 6.6 17.2C6.6 18.35 7.65 19.3 8.95 19.3C10.25 19.3 11.3 18.35 11.3 17.2V11.2L15.8 10V13.9C15.4 13.7 14.95 13.6 14.45 13.6C13.15 13.6 12.1 14.55 12.1 15.7C12.1 16.85 13.15 17.8 14.45 17.8C15.75 17.8 16.8 16.85 16.8 15.7V7.9C16.8 7.35 16.32 6.96 15.8 7.1Z"
            fill="#FFFFFF"
          />
        </svg>
      );

    case "pdf":
    case "word":
    case "excel":
    case "ppt":
    case "doc": {
      const accent =
        kind === "pdf"
          ? { top: "#EF4444", bot: "#B91C1C", tag: "PDF" }
          : kind === "word"
            ? { top: "#3B82F6", bot: "#1D4ED8", tag: "DOC" }
            : kind === "excel"
              ? { top: "#22C55E", bot: "#15803D", tag: "XLS" }
              : kind === "ppt"
                ? { top: "#F97316", bot: "#C2410C", tag: "PPT" }
                : { top: "#0EA5E9", bot: "#0369A1", tag: "" };
      return (
        <svg width={size} height={size} viewBox="0 0 24 24" fill="none" className="idm-fluent-file-svg" aria-hidden="true">
          <defs>
            <linearGradient id={`${uid}-p`} x1="4" y1="2" x2="20" y2="22" gradientUnits="userSpaceOnUse">
              <stop offset="0%" stopColor="#FFFFFF" />
              <stop offset="100%" stopColor="#F1F5F9" />
            </linearGradient>
            <linearGradient id={`${uid}-a`} x1="3" y1="12" x2="20" y2="20" gradientUnits="userSpaceOnUse">
              <stop offset="0%" stopColor={accent.top} />
              <stop offset="100%" stopColor={accent.bot} />
            </linearGradient>
          </defs>
          <path
            d="M5.5 2.4H14.2L19.5 7.7V19.6C19.5 20.7 18.6 21.6 17.5 21.6H5.5C4.4 21.6 3.5 20.7 3.5 19.6V4.4C3.5 3.3 4.4 2.4 5.5 2.4Z"
            fill={`url(#${uid}-p)`}
            stroke="#CBD5E1"
            strokeWidth="0.95"
          />
          <path d="M14 2.4V7.2C14 7.75 14.45 8.2 15 8.2H19.5L14 2.4Z" fill="#CBD5E1" />
          <rect x="6" y="10.2" width="10.5" height="1.4" rx="0.7" fill="#94A3B8" fillOpacity="0.65" />
          <rect x="6" y="13" width="8" height="1.4" rx="0.7" fill="#94A3B8" fillOpacity="0.45" />
          {accent.tag ? (
            <>
              <rect x="3" y="14.6" width="15" height="5.6" rx="1.6" fill={`url(#${uid}-a)`} />
              <text
                x="10.5"
                y="18.7"
                textAnchor="middle"
                fill="#FFFFFF"
                fontSize="4.6"
                fontWeight="800"
                fontFamily="Segoe UI, system-ui, sans-serif"
              >
                {accent.tag}
              </text>
            </>
          ) : (
            <rect x="6" y="6.6" width="5.5" height="1.8" rx="0.9" fill={`url(#${uid}-a)`} />
          )}
        </svg>
      );
    }

    default:
      return (
        <svg width={size} height={size} viewBox="0 0 24 24" fill="none" className="idm-fluent-file-svg" aria-hidden="true">
          <defs>
            <linearGradient id={`${uid}-o`} x1="4" y1="2" x2="20" y2="22" gradientUnits="userSpaceOnUse">
              <stop offset="0%" stopColor="#FFFFFF" />
              <stop offset="100%" stopColor="#E2E8F0" />
            </linearGradient>
          </defs>
          <path
            d="M5.5 2.4H14.2L19.5 7.7V19.6C19.5 20.7 18.6 21.6 17.5 21.6H5.5C4.4 21.6 3.5 20.7 3.5 19.6V4.4C3.5 3.3 4.4 2.4 5.5 2.4Z"
            fill={`url(#${uid}-o)`}
            stroke="#94A3B8"
            strokeWidth="0.95"
          />
          <path d="M14 2.4V7.2C14 7.75 14.45 8.2 15 8.2H19.5L14 2.4Z" fill="#CBD5E1" />
          <rect x="6.5" y="11" width="9.5" height="1.5" rx="0.75" fill="#94A3B8" fillOpacity="0.65" />
          <rect x="6.5" y="14.2" width="7" height="1.5" rx="0.75" fill="#94A3B8" fillOpacity="0.5" />
        </svg>
      );
  }
};

export interface FileTypeIconProps {
  filename: string;
  savePath?: string | null;
  completed?: boolean;
  category: DownloadCategory;
  size?: number;
  className?: string;
}

export const FileTypeIcon: React.FC<FileTypeIconProps> = ({
  filename,
  savePath,
  completed = false,
  category,
  size = 20,
  className,
}) => {
  const { key, canQueryOs } = computeIconLookupKey(filename, savePath, completed, category);
  const [iconUrl, setIconUrl] = useState<string | null>(() =>
    canQueryOs && iconCache.has(key) ? (iconCache.get(key) ?? null) : null
  );

  useEffect(() => {
    if (!canQueryOs || !isTauriRuntime()) {
      setIconUrl(null);
      return;
    }
    if (iconCache.has(key)) {
      setIconUrl(iconCache.get(key) ?? null);
      return;
    }
    let alive = true;
    void fetchNativeIconCached(key, filename, savePath, completed).then((uri) => {
      if (alive) setIconUrl(uri);
    });
    return () => {
      alive = false;
    };
  }, [key, canQueryOs, filename, savePath, completed]);

  return (
    <span
      className={`idm-file-icon-wrap ${className ?? ""}`}
      style={{ width: size, height: size }}
    >
      {iconUrl ? (
        <img
          src={iconUrl}
          width={size}
          height={size}
          className="idm-native-file-ico"
          alt=""
          draggable={false}
          onError={() => setIconUrl(null)}
        />
      ) : (
        <FluentFileSvg filename={filename} category={category} size={size} />
      )}
    </span>
  );
};

// ============================================================================
// 3. Multi-Tone Windows 11 Fluent / IDM 6.43 Toolbar Icons (22x22)
// ============================================================================

interface IconSizeProps {
  size?: number;
}

export const ToolbarAddIcon: React.FC<IconSizeProps> = ({ size = 22 }) => {
  const uid = useSafeSvgId("tb-add");
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="none" className="idm-tb-svg" aria-hidden="true">
      <defs>
        <linearGradient id={`${uid}-g`} x1="2" y1="2" x2="18" y2="18" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#38BDF8" />
          <stop offset="100%" stopColor="#0284C7" />
        </linearGradient>
        <linearGradient id={`${uid}-p`} x1="12" y1="12" x2="22" y2="22" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#34D399" />
          <stop offset="100%" stopColor="#16A34A" />
        </linearGradient>
      </defs>
      <circle cx="10.5" cy="10.5" r="8" fill={`url(#${uid}-g)`} />
      <ellipse cx="10.5" cy="10.5" rx="3.8" ry="7.8" stroke="#FFFFFF" strokeOpacity="0.6" strokeWidth="1.1" />
      <path d="M2.8 10.5H18.2M4.3 6.7H16.7M4.3 14.3H16.7" stroke="#FFFFFF" strokeOpacity="0.55" strokeWidth="1.05" />
      <circle cx="17.2" cy="17.2" r="5.3" fill={`url(#${uid}-p)`} stroke="#FFFFFF" strokeWidth="1.3" />
      <path d="M17.2 14.7V19.7M14.7 17.2H19.7" stroke="#FFFFFF" strokeWidth="1.8" strokeLinecap="round" />
    </svg>
  );
};

export const ToolbarResumeIcon: React.FC<IconSizeProps> = ({ size = 22 }) => {
  const uid = useSafeSvgId("tb-res");
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="none" className="idm-tb-svg" aria-hidden="true">
      <defs>
        <linearGradient id={`${uid}-g`} x1="3" y1="2" x2="21" y2="22" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#34D399" />
          <stop offset="55%" stopColor="#16A34A" />
          <stop offset="100%" stopColor="#15803D" />
        </linearGradient>
      </defs>
      <circle cx="12" cy="12" r="9.5" fill={`url(#${uid}-g)`} />
      <path d="M6.2 6.8C8 4.8 10.6 3.8 13.5 4.2" stroke="#FFFFFF" strokeOpacity="0.4" strokeWidth="1.2" strokeLinecap="round" />
      <path d="M9.7 8.1C9.7 7.45 10.42 7.06 10.97 7.4L16.7 11.3C17.2 11.62 17.2 12.38 16.7 12.7L10.97 16.6C10.42 16.94 9.7 16.55 9.7 15.9V8.1Z" fill="#FFFFFF" />
    </svg>
  );
};

export const ToolbarPauseIcon: React.FC<IconSizeProps> = ({ size = 22 }) => {
  const uid = useSafeSvgId("tb-pau");
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="none" className="idm-tb-svg" aria-hidden="true">
      <defs>
        <linearGradient id={`${uid}-g`} x1="3" y1="2" x2="21" y2="22" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#FCD34D" />
          <stop offset="50%" stopColor="#F59E0B" />
          <stop offset="100%" stopColor="#D97706" />
        </linearGradient>
      </defs>
      <circle cx="12" cy="12" r="9.5" fill={`url(#${uid}-g)`} />
      <rect x="8.3" y="7.8" width="2.7" height="8.4" rx="1.1" fill="#FFFFFF" />
      <rect x="13" y="7.8" width="2.7" height="8.4" rx="1.1" fill="#FFFFFF" />
    </svg>
  );
};

export const ToolbarPauseAllIcon: React.FC<IconSizeProps> = ({ size = 22 }) => {
  const uid = useSafeSvgId("tb-all");
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="none" className="idm-tb-svg" aria-hidden="true">
      <defs>
        <linearGradient id={`${uid}-g`} x1="3" y1="2" x2="21" y2="22" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#FB7185" />
          <stop offset="50%" stopColor="#EF4444" />
          <stop offset="100%" stopColor="#B91C1C" />
        </linearGradient>
      </defs>
      <path
        d="M8.3 2.5H15.7L21.5 8.3V15.7L15.7 21.5H8.3L2.5 15.7V8.3L8.3 2.5Z"
        fill={`url(#${uid}-g)`}
      />
      <rect x="7.8" y="7.8" width="8.4" height="8.4" rx="1.6" fill="#FFFFFF" />
    </svg>
  );
};

export const ToolbarDeleteIcon: React.FC<IconSizeProps> = ({ size = 22 }) => {
  const uid = useSafeSvgId("tb-del");
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="none" className="idm-tb-svg" aria-hidden="true">
      <defs>
        <linearGradient id={`${uid}-lid`} x1="4" y1="3" x2="20" y2="8" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#F87171" />
          <stop offset="100%" stopColor="#DC2626" />
        </linearGradient>
        <linearGradient id={`${uid}-bin`} x1="5" y1="8" x2="19" y2="21" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#E2E8F0" />
          <stop offset="100%" stopColor="#94A3B8" />
        </linearGradient>
      </defs>
      <path d="M9.2 4.3C9.2 3.58 9.78 3 10.5 3H13.5C14.22 3 14.8 3.58 14.8 4.3V5.4H9.2V4.3Z" fill="#DC2626" />
      <rect x="4" y="5.1" width="16" height="2.6" rx="1.3" fill={`url(#${uid}-lid)`} />
      <path d="M6.1 8.5H17.9L17 19.3C16.9 20.35 16.05 21.1 15 21.1H9C7.95 21.1 7.1 20.35 7 19.3L6.1 8.5Z" fill={`url(#${uid}-bin)`} stroke="#64748B" strokeWidth="0.7" />
      <path d="M9.6 11.2V18.2M12 11.2V18.2M14.4 11.2V18.2" stroke="#475569" strokeOpacity="0.65" strokeWidth="1.35" strokeLinecap="round" />
    </svg>
  );
};

export const ToolbarSettingsIcon: React.FC<IconSizeProps> = ({ size = 22 }) => {
  const uid = useSafeSvgId("tb-set");
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="none" className="idm-tb-svg" aria-hidden="true">
      <defs>
        <linearGradient id={`${uid}-m`} x1="3" y1="2" x2="21" y2="22" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#CBD5E1" />
          <stop offset="55%" stopColor="#64748B" />
          <stop offset="100%" stopColor="#475569" />
        </linearGradient>
        <linearGradient id={`${uid}-c`} x1="8" y1="8" x2="16" y2="16" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#38BDF8" />
          <stop offset="100%" stopColor="#0284C7" />
        </linearGradient>
      </defs>
      <path
        d="M10.3 2.4H13.7L14.3 4.8C15 5 15.6 5.3 16.2 5.7L18.4 4.5L20.8 6.9L19.6 9.1C20 9.7 20.3 10.3 20.5 11L22.6 11.6V15L20.2 15.6C20 16.3 19.7 16.9 19.3 17.5L20.5 19.7L18.1 22.1L15.9 20.9C15.3 21.3 14.7 21.6 14 21.8L13.4 23.6H10.6L10 21.8C9.3 21.6 8.7 21.3 8.1 20.9L5.9 22.1L3.5 19.7L4.7 17.5C4.3 16.9 4 16.3 3.8 15.6L1.4 15V11.6L3.5 11C3.7 10.3 4 9.7 4.4 9.1L3.2 6.9L5.6 4.5L7.8 5.7C8.4 5.3 9 5 9.7 4.8L10.3 2.4Z"
        transform="translate(0 -0.6) scale(0.96 0.96) translate(0.5 0.5)"
        fill={`url(#${uid}-m)`}
      />
      <circle cx="12" cy="12" r="4.6" fill="#FFFFFF" />
      <circle cx="12" cy="12" r="3.1" fill={`url(#${uid}-c)`} />
    </svg>
  );
};

export const ToolbarGrabberIcon: React.FC<IconSizeProps> = ({ size = 22 }) => {
  const uid = useSafeSvgId("tb-grb");
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="none" className="idm-tb-svg" aria-hidden="true">
      <defs>
        <linearGradient id={`${uid}-g`} x1="2" y1="2" x2="20" y2="20" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#60A5FA" />
          <stop offset="55%" stopColor="#2563EB" />
          <stop offset="100%" stopColor="#1E40AF" />
        </linearGradient>
        <linearGradient id={`${uid}-b`} x1="13" y1="13" x2="22" y2="22" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#34D399" />
          <stop offset="100%" stopColor="#059669" />
        </linearGradient>
      </defs>
      <circle cx="11" cy="11" r="8.5" fill={`url(#${uid}-g)`} />
      <ellipse cx="11" cy="11" rx="4.1" ry="8.3" stroke="#DBEAFE" strokeOpacity="0.65" strokeWidth="1.1" />
      <path d="M2.8 11H19.2M4.4 7H17.6M4.4 15H17.6" stroke="#DBEAFE" strokeOpacity="0.6" strokeWidth="1.05" />
      <circle cx="17.4" cy="17.4" r="5" fill={`url(#${uid}-b)`} stroke="#FFFFFF" strokeWidth="1.2" />
      <path d="M17.4 15V19.2M15.6 17.6L17.4 19.4L19.2 17.6" stroke="#FFFFFF" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
};

// ============================================================================
// 4. Multi-Tone Windows 11 Folder & Status/Tool Sidebar Icons (16x16)
// ============================================================================

const Win11FolderBase: React.FC<{
  size?: number;
  backColor: string;
  frontTop: string;
  frontBot: string;
  children?: React.ReactNode;
}> = ({ size = 16, backColor, frontTop, frontBot, children }) => {
  const uid = useSafeSvgId("sb-fld");
  return (
    <svg width={size} height={size} viewBox="0 0 20 20" fill="none" className="idm-sb-svg" aria-hidden="true">
      <defs>
        <linearGradient id={`${uid}-f`} x1="2" y1="6" x2="18" y2="17" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor={frontTop} />
          <stop offset="100%" stopColor={frontBot} />
        </linearGradient>
      </defs>
      <path
        d="M2 5.2C2 4.2 2.8 3.4 3.8 3.4H7.5C8 3.4 8.5 3.65 8.85 4.05L9.9 5.3H16.2C17.2 5.3 18 6.1 18 7.1V15.2C18 16.2 17.2 17 16.2 17H3.8C2.8 17 2 16.2 2 15.2V5.2Z"
        fill={backColor}
      />
      <rect x="2" y="6.6" width="16" height="10.4" rx="1.9" fill={`url(#${uid}-f)`} />
      <path d="M3.8 7.1H16.2" stroke="#FFFFFF" strokeOpacity="0.45" strokeWidth="0.8" strokeLinecap="round" />
      {children}
    </svg>
  );
};

export const SidebarAllFolderIcon: React.FC<IconSizeProps> = ({ size = 16 }) => (
  <Win11FolderBase size={size} backColor="#D97706" frontTop="#FDE047" frontBot="#F59E0B">
    <circle cx="14.6" cy="14.2" r="4" fill="#0284C7" stroke="#FFFFFF" strokeWidth="1" />
    <path d="M14.6 12.4V15.6M13.3 14.5L14.6 15.8L15.9 14.5" stroke="#FFFFFF" strokeWidth="1.2" strokeLinecap="round" strokeLinejoin="round" />
  </Win11FolderBase>
);

export const SidebarArchivesFolderIcon: React.FC<IconSizeProps> = ({ size = 16 }) => (
  <Win11FolderBase size={size} backColor="#B45309" frontTop="#FCD34D" frontBot="#D97706">
    <rect x="8.8" y="6.6" width="2.4" height="10.4" fill="#334155" fillOpacity="0.82" />
    <rect x="9.3" y="7.8" width="1.4" height="1.1" rx="0.3" fill="#F8FAFC" />
    <rect x="9.3" y="9.8" width="1.4" height="1.1" rx="0.3" fill="#F8FAFC" />
    <rect x="9.1" y="12.2" width="1.8" height="2.4" rx="0.5" fill="#F8FAFC" />
  </Win11FolderBase>
);

export const SidebarDocumentsFolderIcon: React.FC<IconSizeProps> = ({ size = 16 }) => (
  <Win11FolderBase size={size} backColor="#1D4ED8" frontTop="#93C5FD" frontBot="#2563EB">
    <rect x="6.5" y="9.1" width="7" height="1.25" rx="0.6" fill="#FFFFFF" fillOpacity="0.92" />
    <rect x="6.5" y="11.5" width="5.2" height="1.25" rx="0.6" fill="#FFFFFF" fillOpacity="0.82" />
    <rect x="6.5" y="13.9" width="3.8" height="1.25" rx="0.6" fill="#FFFFFF" fillOpacity="0.72" />
  </Win11FolderBase>
);

export const SidebarAudioFolderIcon: React.FC<IconSizeProps> = ({ size = 16 }) => (
  <Win11FolderBase size={size} backColor="#BE185D" frontTop="#F9A8D4" frontBot="#DB2777">
    <path
      d="M12.6 8.8L9.2 9.6V13.6C8.9 13.45 8.5 13.4 8.15 13.45C7.35 13.55 6.8 14.15 6.9 14.85C7 15.55 7.75 16 8.55 15.9C9.3 15.8 9.85 15.25 9.85 14.6V11.2L12.6 10.5V12.8C12.3 12.65 11.9 12.6 11.55 12.65C10.75 12.75 10.2 13.35 10.3 14.05C10.4 14.75 11.15 15.2 11.95 15.1C12.7 15 13.25 14.45 13.25 13.8V9.3C13.25 8.95 12.92 8.72 12.6 8.8Z"
      fill="#FFFFFF"
    />
  </Win11FolderBase>
);

export const SidebarProgramsFolderIcon: React.FC<IconSizeProps> = ({ size = 16 }) => (
  <Win11FolderBase size={size} backColor="#047857" frontTop="#6EE7B7" frontBot="#059669">
    <rect x="6.2" y="9" width="7.6" height="5.6" rx="1.2" fill="#FFFFFF" fillOpacity="0.92" />
    <rect x="6.2" y="9" width="7.6" height="1.9" rx="0.8" fill="#047857" fillOpacity="0.7" />
  </Win11FolderBase>
);

export const SidebarVideosFolderIcon: React.FC<IconSizeProps> = ({ size = 16 }) => (
  <Win11FolderBase size={size} backColor="#6D28D9" frontTop="#C4B5FD" frontBot="#7C3AED">
    <path d="M8.5 9.4C8.5 8.95 9 8.68 9.38 8.92L12.9 11.2C13.25 11.42 13.25 11.95 12.9 12.18L9.38 14.45C9 14.7 8.5 14.42 8.5 13.97V9.4Z" fill="#FFFFFF" />
  </Win11FolderBase>
);

export const SidebarOtherFolderIcon: React.FC<IconSizeProps> = ({ size = 16 }) => (
  <Win11FolderBase size={size} backColor="#475569" frontTop="#CBD5E1" frontBot="#64748B" />
);

export const SidebarDownloadingIcon: React.FC<IconSizeProps> = ({ size = 16 }) => {
  const uid = useSafeSvgId("sb-dl");
  return (
    <svg width={size} height={size} viewBox="0 0 20 20" fill="none" className="idm-sb-svg" aria-hidden="true">
      <defs>
        <linearGradient id={`${uid}-g`} x1="2" y1="2" x2="18" y2="18" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#38BDF8" />
          <stop offset="100%" stopColor="#0284C7" />
        </linearGradient>
      </defs>
      <circle cx="10" cy="10" r="7.8" fill={`url(#${uid}-g)`} />
      <path d="M10 6.2V13.2M7.2 10.6L10 13.5L12.8 10.6" stroke="#FFFFFF" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
};

export const SidebarPausedIcon: React.FC<IconSizeProps> = ({ size = 16 }) => {
  const uid = useSafeSvgId("sb-pa");
  return (
    <svg width={size} height={size} viewBox="0 0 20 20" fill="none" className="idm-sb-svg" aria-hidden="true">
      <defs>
        <linearGradient id={`${uid}-g`} x1="2" y1="2" x2="18" y2="18" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#FBBF24" />
          <stop offset="100%" stopColor="#D97706" />
        </linearGradient>
      </defs>
      <circle cx="10" cy="10" r="7.8" fill={`url(#${uid}-g)`} />
      <rect x="7.1" y="6.6" width="2.2" height="6.8" rx="0.9" fill="#FFFFFF" />
      <rect x="10.7" y="6.6" width="2.2" height="6.8" rx="0.9" fill="#FFFFFF" />
    </svg>
  );
};

export const SidebarQueuedIcon: React.FC<IconSizeProps> = ({ size = 16 }) => {
  const uid = useSafeSvgId("sb-qu");
  return (
    <svg width={size} height={size} viewBox="0 0 20 20" fill="none" className="idm-sb-svg" aria-hidden="true">
      <defs>
        <linearGradient id={`${uid}-g`} x1="2" y1="2" x2="18" y2="18" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#818CF8" />
          <stop offset="100%" stopColor="#4F46E5" />
        </linearGradient>
      </defs>
      <circle cx="10" cy="10" r="7.8" fill={`url(#${uid}-g)`} />
      <path d="M10 6.2V10.2L12.8 11.8" stroke="#FFFFFF" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
};

export const SidebarCompletedIcon: React.FC<IconSizeProps> = ({ size = 16 }) => {
  const uid = useSafeSvgId("sb-ok");
  return (
    <svg width={size} height={size} viewBox="0 0 20 20" fill="none" className="idm-sb-svg" aria-hidden="true">
      <defs>
        <linearGradient id={`${uid}-g`} x1="2" y1="2" x2="18" y2="18" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#34D399" />
          <stop offset="100%" stopColor="#16A34A" />
        </linearGradient>
      </defs>
      <circle cx="10" cy="10" r="7.8" fill={`url(#${uid}-g)`} />
      <path d="M6.8 10.2L9 12.5L13.5 7.8" stroke="#FFFFFF" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
};

export const SidebarTurboCopyIcon: React.FC<IconSizeProps> = ({ size = 16 }) => {
  const uid = useSafeSvgId("sb-tc");
  return (
    <svg width={size} height={size} viewBox="0 0 20 20" fill="none" className="idm-sb-svg" aria-hidden="true">
      <defs>
        <linearGradient id={`${uid}-bg`} x1="2" y1="2" x2="18" y2="18" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#3B82F6" />
          <stop offset="100%" stopColor="#1E40AF" />
        </linearGradient>
        <linearGradient id={`${uid}-bolt`} x1="7" y1="4" x2="13" y2="16" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#FEF08A" />
          <stop offset="100%" stopColor="#F59E0B" />
        </linearGradient>
      </defs>
      <rect x="2.2" y="2.2" width="15.6" height="15.6" rx="4" fill={`url(#${uid}-bg)`} />
      <path d="M11 4.4L6.5 10.6H9.8L9 15.6L13.5 9.4H10.2L11 4.4Z" fill={`url(#${uid}-bolt)`} />
    </svg>
  );
};

export const SidebarMediaStudioIcon: React.FC<IconSizeProps> = ({ size = 16 }) => {
  const uid = useSafeSvgId("sb-ms");
  return (
    <svg width={size} height={size} viewBox="0 0 20 20" fill="none" className="idm-sb-svg" aria-hidden="true">
      <defs>
        <linearGradient id={`${uid}-bg`} x1="2" y1="2" x2="18" y2="18" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#8B5CF6" />
          <stop offset="100%" stopColor="#06B6D4" />
        </linearGradient>
      </defs>
      <rect x="2.2" y="2.2" width="15.6" height="15.6" rx="4" fill={`url(#${uid}-bg)`} />
      <path d="M8.1 7C8.1 6.55 8.6 6.28 8.98 6.52L13.2 9.25C13.55 9.48 13.55 10.02 13.2 10.25L8.98 12.98C8.6 13.22 8.1 12.95 8.1 12.5V7Z" fill="#FFFFFF" />
      <rect x="5.5" y="14.3" width="9" height="1.2" rx="0.6" fill="#FFFFFF" fillOpacity="0.8" />
    </svg>
  );
};
