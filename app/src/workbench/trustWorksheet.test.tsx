// "Trust this worksheet…" asks before it lets a worksheet run Julia and write files.
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { createMockBackend } from "../mock/mockBackend";
import { describeFailure } from "../page/RegionView";
import { S } from "../strings";
import { useWorkbench } from "./useWorkbench";

afterEach(cleanup);

async function untrustedSheet() {
  const backend = createMockBackend({ fast: true });
  const hook = renderHook(() => useWorkbench(backend));
  await waitFor(() => expect(hook.result.current.state.ready).toBe(true));
  await act(async () => hook.result.current.actions.untrust());
  const doc = () => hook.result.current.state.docs.find((d) => d.id === hook.result.current.state.activeId)!;
  expect(doc().view.trusted).toBe(false);
  return { backend, hook, doc };
}

async function answer(hook: Awaited<ReturnType<typeof untrustedSheet>>["hook"], choice: string) {
  let asking!: Promise<unknown>;
  act(() => { asking = hook.result.current.actions.trust(); });
  await waitFor(() => expect(hook.result.current.state.prompt?.title).toBe(S.confirm.trustTitle));
  expect(hook.result.current.state.prompt?.message).toContain("write files");
  await act(async () => hook.result.current.actions.answer(choice));
  await act(async () => { await asking; });
}

it("trusts the worksheet only after a yes", async () => {
  const { backend, hook, doc } = await untrustedSheet();
  const set = vi.spyOn(backend, "setWorksheetTrusted");
  await answer(hook, "cancel");
  expect(set).not.toHaveBeenCalled();
  expect(doc().view.trusted).toBe(false);

  await answer(hook, "trust");
  expect(set).toHaveBeenCalledWith(doc().id, true);
  expect(doc().view.trusted).toBe(true);
});

it("asks nothing for a worksheet that is already trusted", async () => {
  const { backend, hook } = await untrustedSheet();
  await answer(hook, "trust");
  const set = vi.spyOn(backend, "setWorksheetTrusted");
  await act(async () => hook.result.current.actions.trust());
  expect(hook.result.current.state.prompt).toBeNull();
  expect(set).not.toHaveBeenCalled();
});

it("names a region that was not run for lack of trust", () => {
  expect(describeFailure("not_trusted", "this region writes files")).toBe("Not run: this region writes files");
});
