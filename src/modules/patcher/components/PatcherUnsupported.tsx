import { Monitor } from "lucide-react";

import { usePlatformSupport } from "@/hooks";

// The backend only reports macOS as unsupported when the architecture isn't
// Apple Silicon (see `patcher_available` in commands/platform.rs), so seeing
// this component render with `os: "macos"` unambiguously means an Intel Mac.
function reasonFor(os: string | undefined) {
  if (os === "macos") {
    return "The overlay patcher requires an Apple Silicon Mac.";
  }
  return "The overlay patcher requires Windows or an Apple Silicon Mac.";
}

export function PatcherUnsupported() {
  const { data: platform } = usePlatformSupport();

  return (
    <div className="flex items-center gap-3 rounded-lg border border-surface-600 bg-surface-800/50 px-4 py-3">
      <Monitor className="h-5 w-5 shrink-0 text-surface-400" />
      <div className="flex flex-col">
        <span className="text-sm font-medium text-surface-200">
          Patcher not available on this platform
        </span>
        <span className="text-xs text-surface-400">
          Mod management works normally. {reasonFor(platform?.os)}
        </span>
      </div>
    </div>
  );
}
