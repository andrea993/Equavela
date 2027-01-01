import { afterEach, describe, expect, it, vi } from "vitest";
import { readClipboard, setNativeClipboardReader } from "./clipboard";

const webRead = (readText: () => Promise<string>) => vi.stubGlobal("navigator", { clipboard: { readText } });

describe("reading the clipboard outside a key press", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
    setNativeClipboardReader(null);
  });

  it("takes the web view's text, an empty one too", async () => {
    const native = vi.fn(async () => "native");
    setNativeClipboardReader(native);
    webRead(async () => "");
    expect(await readClipboard()).toBe("");
    expect(native).not.toHaveBeenCalled();
  });

  it("asks the native reader when the web view refuses", async () => {
    webRead(async () => { throw new Error("NotAllowedError"); });
    expect(await readClipboard()).toBeNull();
    setNativeClipboardReader(async () => "(1 + w)/(1 - w)");
    expect(await readClipboard()).toBe("(1 + w)/(1 - w)");
    setNativeClipboardReader(async () => { throw new Error("no display"); });
    expect(await readClipboard()).toBeNull();
  });
});
