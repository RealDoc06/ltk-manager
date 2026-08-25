// @vitest-environment happy-dom

import { screen, waitFor } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import { mockInvoke } from "@/test/mocks/tauri";
import { renderWithProviders } from "@/test/utils";

import { PatcherUnsupported } from "./PatcherUnsupported";

function mockPlatform(os: string) {
  mockInvoke.mockImplementation((cmd: string) => {
    switch (cmd) {
      case "get_platform_support":
        return Promise.resolve({
          ok: true,
          value: { os, patcherAvailable: false, hotkeysAvailable: false },
        });
      default:
        return Promise.resolve({ ok: true, value: null });
    }
  });
}

describe("PatcherUnsupported", () => {
  it("names Apple Silicon specifically on an Intel Mac", async () => {
    mockPlatform("macos");
    renderWithProviders(<PatcherUnsupported />);

    await waitFor(() =>
      expect(
        screen.getByText("The overlay patcher requires an Apple Silicon Mac."),
      ).toBeInTheDocument(),
    );
  });

  it("falls back to the general reason on other platforms", async () => {
    mockPlatform("linux");
    renderWithProviders(<PatcherUnsupported />);

    await waitFor(() =>
      expect(
        screen.getByText("The overlay patcher requires Windows or an Apple Silicon Mac."),
      ).toBeInTheDocument(),
    );
  });
});
