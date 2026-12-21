import "$styles/global.css";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import { render } from "vitest-browser-svelte";
import { flushSync } from "svelte";
import { tabs } from "$domain/tabs";
import { getTabParent, recordTabLineage } from "$features/tabs/lib/tab-lineage.svelte";
import { surface } from "$domain/surface";
import { revision, tabFixture } from "$shared/testing/fixtures";
import { emitNativeEvent } from "$shared/testing/native-events";
import type { SidebarNodeView, TabView } from "$shared/ipc/bindings";
import TopBar from "../TopBar.svelte";

const native = vi.hoisted(() => ({
  mute: vi.fn(),
  close: vi.fn(),
  move: vi.fn(),
  menu: vi.fn(),
  run: vi.fn(),
}));
vi.mock("$domain/webext", async (original) => {
  const { webext } = await original<typeof import("$domain/webext")>();
  return { webext: { ...webext, isAvailable: () => true } };
});

vi.mock("$shared/ipc/bindings", async () => {
  const { mockBindings } = await import("$shared/testing/bindings");
  return mockBindings({
    tabsBootstrap: async () => {},
    runCommand: native.run,
    tabMenuPopup: native.menu,
    sidebarSetHidden: async () => {},
    profilesGet: async () => ({ status: "ok", data: null }),
    tabSetMuted: native.mute,
    tabsClose: native.close,
    tabsSetEssential: native.move,
    tabDragOver: async () => {},
  });
});

let version = 0;
function project(all: TabView[], active: string, nodes?: SidebarNodeView[]) {
  emitNativeEvent("itemsChanged", {
    projection_revision: revision(++version),
    profile: null,
    spaces: [],
    active_space_id: null,
    nodes:
      nodes ??
      all.map((tab) => ({
        id: tab.id,
        parent_id: null,
        section: "today",
        kind: { type: "tab", tab_id: tab.id },
      })),
    tabs: all,
    active,
    split_group: null,
  });
  flushSync();
}

test.each([720, 1900])("store button stays between tabs and favorites at %ipx", async (width) => {
  await page.viewport(width, 500);
  const tab = tabFixture({
    id: "store",
    projection_revision: revision(version + 1),
    url: "https://chromewebstore.google.com/detail/test/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
  });
  const favorite = tabFixture({
    id: "favorite",
    title: "Saved page",
    projection_revision: revision(version + 1),
  });
  project([favorite, tab], tab.id, [
    {
      id: favorite.id,
      parent_id: null,
      section: "favorites",
      kind: { type: "tab", tab_id: favorite.id },
    },
    { id: tab.id, parent_id: null, section: "today", kind: { type: "tab", tab_id: tab.id } },
  ]);
  const screen = await render(TopBar, { onSelect: vi.fn(), onSettings: vi.fn() });
  await frames();
  const rect = (selector: string) =>
    screen.container.querySelector(selector)!.getBoundingClientRect();
  const button = rect("[data-extension-store-install]");
  const field = rect(".address-field");
  const row = rect(".nav-row");
  expect(button.width).toBeGreaterThan(0);
  expect(button.left).toBeGreaterThanOrEqual(field.right);
  expect(button.right).toBeLessThanOrEqual(rect(".page-address").right + 1);
  expect(row.height).toBeLessThanOrEqual(36);
  for (const control of [button, field]) {
    expect(control.top).toBeGreaterThanOrEqual(row.top);
    expect(control.bottom).toBeLessThanOrEqual(row.bottom);
    expect(control.top).toBeGreaterThanOrEqual(rect(".tab-row").bottom);
    expect(control.bottom).toBeLessThanOrEqual(rect(".saved-bar").top);
  }
  await screen.unmount();
});

function manyTabs() {
  return Array.from({ length: 40 }, (_, i) =>
    tabFixture({
      id: `tab-${i}`,
      projection_revision: revision(version + 1),
      title: `Tab ${i}: a very long title that must truncate before any controls disappear`,
      url: `https://site${i}.example/`,
      audio: { muted: false, can_mute: true },
    }),
  );
}

beforeEach(async () => {
  vi.clearAllMocks();
  native.run.mockResolvedValue({ accepted: true, operation_id: null });
  native.menu.mockResolvedValue(true);
  native.mute.mockResolvedValue({ accepted: true, operation_id: null });
  native.close.mockResolvedValue({ accepted: true, operation_id: null });
  native.move.mockResolvedValue({ accepted: true, operation_id: null });
  localStorage.setItem("aether.topbar.pinned", "true");
  await tabs.init();
});

afterEach(() => {
  tabs.dispose();
  surface.dispose();
  document.documentElement.removeAttribute("data-theme");
  document.documentElement.removeAttribute("dir");
  localStorage.removeItem("aether.topbar.pinned");
});

const frames = async () => {
  for (let i = 0; i < 4; i++) await new Promise(requestAnimationFrame);
};

for (const theme of ["light", "dark"]) {
  for (const width of [480, 800, 1280]) {
    test(`${theme} at ${width}px: passive tabs compress without clipping the active controls`, async () => {
      await page.viewport(width, 500);
      document.documentElement.dataset.theme = theme;
      project(manyTabs(), "tab-0");
      const screen = await render(TopBar, { onSelect: vi.fn(), onSettings: vi.fn() });
      await frames();
      const strip = screen.container.querySelector<HTMLElement>(".tab-strip")!;
      expect(getComputedStyle(strip).overflowX).toBe("hidden");
      expect(strip.scrollWidth).toBeGreaterThan(strip.clientWidth);
      const rows = [...strip.querySelectorAll<HTMLElement>(".strip-tab")];
      expect(rows).toHaveLength(40);
      expect(rows[0]!.offsetTop).toBe(rows[39]!.offsetTop);

      const active = rows[0]!;
      const passive = rows[1]!;
      const bounds = active.getBoundingClientRect();
      const stripBounds = strip.getBoundingClientRect();
      expect(bounds.width).toBeGreaterThanOrEqual(75);
      expect(active.querySelector(".tab-close")).not.toBeNull();
      expect(active.querySelector(".tab-audio")).not.toBeNull();
      expect(passive.getBoundingClientRect().width).toBeLessThan(60);
      expect(bounds.left).toBeGreaterThanOrEqual(stripBounds.left - 1);
      expect(bounds.right).toBeLessThanOrEqual(stripBounds.right + 1);
      for (const control of active.querySelectorAll<HTMLButtonElement>("button")) {
        const rect = control.getBoundingClientRect();
        expect(rect.width).toBe(24);
        expect(rect.height).toBe(24);
        expect(rect.left).toBeGreaterThanOrEqual(bounds.left);
        expect(rect.right).toBeLessThanOrEqual(bounds.right);
        expect(control.title).toBeTruthy();
        expect(control.getAttribute("aria-label")).toBeTruthy();
      }
      const icon = passive.querySelector(".tab-icon")!.getBoundingClientRect();
      expect(icon.width).toBeGreaterThanOrEqual(15);
      expect(getComputedStyle(passive.querySelector(".tab-title")!).display).toBe("none");
      expect(passive.querySelector(".tab-audio")!.getBoundingClientRect().width).toBe(24);
      expect(passive.querySelector(".tab-close")).toBeNull();

      const geometry = () => rows.map((row) => ({ start: row.offsetLeft, width: row.offsetWidth }));
      const before = geometry();
      const background = getComputedStyle(active).backgroundColor;
      expect(background).not.toBe(getComputedStyle(passive).backgroundColor);
      expect(getComputedStyle(active, "::after").height).toBe("3px");
      await page.getByRole("tab").nth(1).hover();
      await expect.poll(() => getComputedStyle(passive).backgroundColor).not.toBe("rgba(0, 0, 0, 0)");
      expect(getComputedStyle(passive).backgroundColor).not.toBe(background);
      expect(geometry()).toEqual(before);
      project(manyTabs(), "tab-1");
      await frames();
      expect(passive.offsetWidth).toBeGreaterThanOrEqual(75);
      expect(active.offsetWidth).toBeLessThan(60);
    });
  }
}

test("moderate density compresses in one row without manual overflow", async () => {
  await page.viewport(1280, 500);
  const mixed = manyTabs()
    .slice(0, 24)
    .map((tab, i) => (i < 2 ? tab : { ...tab, audio: null }));
  project(mixed, "tab-0");
  const screen = await render(TopBar, { onSelect: vi.fn(), onSettings: vi.fn() });
  await frames();
  const strip = screen.container.querySelector<HTMLElement>(".tab-strip")!;
  const rows = [...strip.querySelectorAll<HTMLElement>(".strip-tab")];
  expect(rows).toHaveLength(24);
  expect(strip.scrollWidth).toBeLessThanOrEqual(strip.clientWidth + 1);
  expect(screen.container.querySelector(".strip-arrow")).toBeNull();
  expect(rows.every((row) => row.offsetTop === rows[0]!.offsetTop)).toBe(true);
  expect(rows[1]!.offsetWidth).toBeLessThan(100);
});

test("dense overflow responds to its arrows, not to vertical or horizontal wheel input", async () => {
  await page.viewport(620, 500);
  project(manyTabs(), "tab-0");
  const screen = await render(TopBar, { onSelect: vi.fn(), onSettings: vi.fn() });
  await frames();
  const strip = screen.container.querySelector<HTMLElement>(".tab-strip")!;
  expect(strip.scrollWidth).toBeGreaterThan(strip.clientWidth);
  const offset = strip.scrollLeft;
  for (const delta of [{ deltaX: 80 }, { deltaY: 80 }, { deltaY: 80, ctrlKey: true }]) {
    strip.dispatchEvent(new WheelEvent("wheel", { ...delta, bubbles: true, cancelable: true }));
  }
  await frames();
  expect(strip.scrollLeft).toBe(offset);
  expect(getComputedStyle(strip).overflowX).toBe("hidden");
  const arrows = screen.container.querySelectorAll<HTMLButtonElement>(".strip-arrow");
  expect(arrows).toHaveLength(2);
  await userEvent.click(arrows[1]!);
  await expect.poll(() => strip.scrollLeft).toBeGreaterThan(offset);
});

test("upper middle press cancels panning and closes only its actual auxclick target", async () => {
  await page.viewport(800, 500);
  groupedTabs();
  const onSelect = vi.fn();
  const screen = await render(TopBar, { onSelect, onSettings: vi.fn() });
  const strip = screen.container.querySelector<HTMLElement>(".tab-strip")!;
  const row = strip.querySelector<HTMLElement>('[data-topbar-tab="tab-1"]')!;
  const second = strip.querySelector<HTMLElement>('[data-topbar-tab="tab-0"]')!;
  const chip = strip.querySelector<HTMLElement>(".group-chip")!;
  const dispatch = (target: HTMLElement, type: string, button: number) =>
    target.dispatchEvent(new MouseEvent(type, { button, bubbles: true, cancelable: true }));
  expect(dispatch(row, "mousedown", 0)).toBe(true);
  expect(dispatch(row, "mousedown", 2)).toBe(true);
  expect(dispatch(row, "mousedown", 1)).toBe(false);
  dispatch(second, "mouseup", 1);
  dispatch(chip, "auxclick", 1);
  dispatch(strip, "auxclick", 1);
  expect(native.close).not.toHaveBeenCalled();
  await userEvent.click(row, { button: "middle" });
  await expect.poll(() => native.close.mock.calls).toEqual([["tab-1"]]);
  expect(onSelect).not.toHaveBeenCalled();
  expect(native.move).not.toHaveBeenCalled();
});

test("middle click does not close the lone start tab", async () => {
  project([tabFixture({ id: "home", title: "Start", url: null })], "home");
  const screen = await render(TopBar, { onSelect: vi.fn(), onSettings: vi.fn() });
  const row = screen.getByRole("tab", { name: "Start" });
  await userEvent.click(row, { button: "middle" });
  expect(native.close).not.toHaveBeenCalled();
});

test.each(["ltr", "rtl"])(
  "%s: active close, passive speaker and silent empty use the same trailing slot",
  async (direction) => {
    await page.viewport(1000, 500);
    document.documentElement.dir = direction;
    const [playing, quiet, active] = manyTabs().slice(0, 3);
    const initial = [playing!, { ...quiet!, audio: null }, { ...active!, audio: null }];
    project(initial, active!.id);
    const onSelect = vi.fn();
    const screen = await render(TopBar, { onSelect, onSettings: vi.fn() });
    const strip = screen.container.querySelector<HTMLElement>(".tab-strip")!;
    const row = (id: string) => strip.querySelector<HTMLElement>(`[data-topbar-tab="${id}"]`)!;
    const close = row(active!.id).querySelector<HTMLButtonElement>(".tab-close")!;
    const quietRow = row(quiet!.id);
    const mutedRow = row(playing!.id);
    const speaker = mutedRow.querySelector<HTMLButtonElement>(".tab-audio")!;

    expect(row(active!.id).querySelectorAll("button")).toHaveLength(1);
    expect(mutedRow.querySelectorAll("button")).toHaveLength(1);
    expect(mutedRow.querySelector(".tab-close")).toBeNull();
    expect(quietRow.querySelector("button")).toBeNull();
    await userEvent.hover(quietRow);
    expect(quietRow.querySelector("button")).toBeNull();

    for (const width of ["210px", "700px"]) {
      strip.style.maxInlineSize = width;
      await frames();
      for (const [tab, slot] of [
        [row(active!.id), close],
        [mutedRow, speaker],
        [quietRow, quietRow.querySelector<HTMLElement>(".tab-slot")!],
      ] as const) {
        const bounds = tab.getBoundingClientRect();
        const button = slot.getBoundingClientRect();
        const trailing = direction === "rtl" ? button.left - bounds.left : bounds.right - button.right;
        expect(button.width).toBe(24);
        expect(trailing).toBeCloseTo(parseFloat(getComputedStyle(tab).paddingInlineEnd), 0);
      }
    }

    const projectAudio = (audio: TabView["audio"]) =>
      project(
        [{ ...playing!, projection_revision: revision(version + 1), audio }, ...initial.slice(1)],
        active!.id,
      );
    speaker.focus();
    await userEvent.keyboard("{Enter}");
    await expect.poll(() => native.mute.mock.calls.at(-1)).toEqual([playing!.id, true]);
    projectAudio({ muted: true, can_mute: true });
    await expect.poll(() => speaker.getAttribute("aria-pressed")).toBe("true");
    await userEvent.click(speaker);
    await expect.poll(() => native.mute.mock.calls.at(-1)).toEqual([playing!.id, false]);
    expect(onSelect).not.toHaveBeenCalled();
    expect(native.close).not.toHaveBeenCalled();

    speaker.focus();
    projectAudio(null);
    await expect.poll(() => mutedRow.querySelector("button")).toBeNull();
    expect(document.activeElement).toBe(mutedRow);
    expect(tabs.activeId()).toBe(active!.id);
    close.focus();
    await userEvent.keyboard(" ");
    await expect.poll(() => native.close.mock.calls.at(-1)).toEqual([active!.id]);
    expect(onSelect).not.toHaveBeenCalled();
  },
);

test.each(["ltr", "rtl"])("%s: plus follows the actual visible end through groups and overflow", async (direction) => {
  await page.viewport(1280, 500);
  document.documentElement.dir = direction;
  const all = manyTabs().map((tab) => ({ ...tab, audio: null }));
  const root = (tab: TabView, parent_id: string | null = null): SidebarNodeView => ({
    id: tab.id,
    parent_id,
    section: "today",
    kind: { type: "tab", tab_id: tab.id },
  });
  const grouped = (count: number, collapsed: boolean, name = "X") => {
    const front = all.slice(2, 2 + count);
    const inside = all.slice(0, 2);
    project([...front, ...inside], front[0]?.id ?? inside[0]!.id, [
      ...front.map((tab) => root(tab)),
      { id: "folder", parent_id: null, section: "today", kind: { type: "folder", name, color: 2, collapsed } },
      ...inside.map((tab) => root(tab, "folder")),
    ]);
  };
  project(all.slice(0, 1), all[0]!.id);
  const screen = await render(TopBar, { onSelect: vi.fn(), onSettings: vi.fn() });
  const stripe = screen.container.querySelector<HTMLElement>(".tab-strip")!;
  const plus = screen.container.querySelector<HTMLButtonElement>(".tab-plus")!;
  const rect = (el: Element) => el.getBoundingClientRect();
  const gap = () => {
    const last = rect(stripe.lastElementChild!);
    return direction === "rtl" ? last.left - rect(plus).right : rect(plus).left - last.right;
  };
  const end = () => direction === "rtl" ? -rect(plus).left : rect(plus).right;

  await frames();
  expect(gap()).toBeCloseTo(4, 0);
  const ordinaryGap = gap();
  grouped(0, true);
  await frames();
  expect(stripe.children).toHaveLength(1);
  expect(stripe.lastElementChild!.classList.contains("group-chip")).toBe(true);
  expect(gap()).toBeCloseTo(ordinaryGap, 0);
  const groupOnly = end();

  grouped(0, true, "A considerably longer collapsed group name");
  await frames();
  expect(end()).toBeGreaterThan(groupOnly);
  expect(gap()).toBeCloseTo(ordinaryGap, 0);

  grouped(2, true);
  await frames();
  expect(stripe.children).toHaveLength(3);
  expect(gap()).toBeCloseTo(ordinaryGap, 0);
  const collapsed = end();

  grouped(2, false);
  await frames();
  expect(stripe.children).toHaveLength(5);
  expect(stripe.lastElementChild!.classList.contains("strip-tab")).toBe(true);
  expect(end()).toBeGreaterThan(collapsed);
  expect(gap()).toBeCloseTo(ordinaryGap, 0);

  grouped(2, true);
  await frames();
  expect(end()).toBeCloseTo(collapsed, 0);
  expect(gap()).toBeCloseTo(ordinaryGap, 0);

  await page.viewport(620, 500);
  grouped(20, true);
  await frames();
  expect(stripe.scrollWidth).toBeGreaterThan(stripe.clientWidth);
  const limit = end();
  grouped(35, true);
  await frames();
  expect(stripe.scrollWidth).toBeGreaterThan(stripe.clientWidth);
  expect(end()).toBeCloseTo(limit, 0);
  const drag = rect(screen.container.querySelector(".drag-space")!);
  expect(drag.width).toBeGreaterThanOrEqual(12);
  expect(direction === "rtl" ? drag.right <= rect(plus).left : drag.left >= rect(plus).right).toBe(true);
});

test.each([
  ["ltr", 480],
  ["rtl", 480],
  ["ltr", 1280],
  ["rtl", 1280],
] as const)("%s at %ipx: active sound toggle stays usable, separate from close", async (direction, width) => {
  await page.viewport(width, 500);
  document.documentElement.dir = direction;
  const all = manyTabs().slice(0, width > 1000 ? 3 : 40);
  const target = all[1]!;
  project(all, all[0]!.id);
  const onSelect = vi.fn();
  const screen = await render(TopBar, { onSelect, onSettings: vi.fn() });
  const row = screen.container.querySelector<HTMLElement>('[data-topbar-tab="tab-1"]')!;
  const active = screen.container.querySelector<HTMLElement>('[data-topbar-tab="tab-0"]')!;
  const speaker = row.querySelector<HTMLButtonElement>(".tab-audio")!;
  await userEvent.click(speaker);
  await expect.poll(() => native.mute.mock.calls).toEqual([[target.id, true]]);
  expect(onSelect).not.toHaveBeenCalled();
  expect(native.close).not.toHaveBeenCalled();

  const projection = (muted: boolean | null, activeId: string) => {
    all[1] = {
      ...target,
      projection_revision: revision(version + 1),
      audio: muted === null ? null : { muted, can_mute: true },
    };
    project(all, activeId);
  };
  projection(true, all[0]!.id);
  await expect.poll(() => speaker.getAttribute("aria-pressed")).toBe("true");
  // The row center can be inside the speaker at this width; select its mark.
  await userEvent.click(row.querySelector<HTMLElement>(".tab-icon")!);
  expect(onSelect).toHaveBeenCalledExactlyOnceWith(target.id);
  speaker.focus();
  projection(true, target.id);
  await frames();
  const close = row.querySelector<HTMLButtonElement>(".tab-close")!;
  expect(row.querySelector(".tab-audio")).toBe(speaker);
  expect(document.activeElement).toBe(speaker);
  expect(active.querySelector(".tab-close")).toBeNull();
  const before = row.getBoundingClientRect().width;
  const a = speaker.getBoundingClientRect();
  const b = close.getBoundingClientRect();
  expect(direction === "rtl" ? b.right <= a.left : a.right <= b.left).toBe(true);
  const glyph = speaker.querySelector("svg")!.getBoundingClientRect();
  const glyphNudge = (glyph.x + glyph.width / 2 - a.x - a.width / 2) *
    (direction === "rtl" ? -1 : 1);
  expect(glyphNudge).toBeCloseTo(3, 0);
  for (const [control, bounds] of [[speaker, a], [close, b]] as const) {
    expect(bounds.width).toBe(24);
    expect(document.elementFromPoint(bounds.x + 12, bounds.y + 12)?.closest("button")).toBe(control);
  }
  await userEvent.keyboard("{Enter}");
  await expect.poll(() => native.mute.mock.calls).toEqual([[target.id, true], [target.id, false]]);
  projection(false, target.id);
  await expect.poll(() => speaker.getAttribute("aria-pressed")).toBe("false");
  expect(row.querySelector(".tab-audio")).toBe(speaker);
  expect(document.activeElement).toBe(speaker);
  expect(row.getBoundingClientRect().width).toBeCloseTo(before, 0);
  expect(row.querySelector(".tab-close")).toBe(close);
  await userEvent.keyboard(" ");
  await expect.poll(() => native.mute.mock.calls.at(-1)).toEqual([target.id, true]);
  projection(true, target.id);
  expect(row.querySelector(".tab-audio")).toBe(speaker);
  await userEvent.click(speaker);
  await expect.poll(() => native.mute.mock.calls.at(-1)).toEqual([target.id, false]);
  projection(false, target.id);
  await expect.poll(() => speaker.getAttribute("aria-pressed")).toBe("false");

  speaker.focus();
  projection(null, target.id);
  await expect.poll(() => row.querySelector(".tab-audio")).toBeNull();
  expect(document.activeElement).toBe(row);
  expect(row.getBoundingClientRect().width).toBeCloseTo(before, 0);
  expect(row.querySelector(".tab-close")).toBe(close);
  expect(tabs.activeId()).toBe(target.id);
  expect(onSelect).toHaveBeenCalledTimes(1);
  await userEvent.click(close);
  await expect.poll(() => native.close.mock.calls).toEqual([[target.id]]);
});

function groupedTabs() {
  const all = manyTabs().slice(0, 2);
  project(all, "tab-0", [
    { id: "folder", parent_id: null, section: "today", kind: { type: "folder", name: "Docs" } },
    ...all.map((tab): SidebarNodeView => ({
      id: tab.id,
      parent_id: "folder",
      section: "today",
      kind: { type: "tab", tab_id: tab.id },
    })),
  ]);
}

test("a group-only strip offers other and following tabs on the exact menu target", async () => {
  groupedTabs();
  const screen = await render(TopBar, { onSelect: vi.fn(), onSettings: vi.fn() });
  for (const id of ["tab-0", "tab-1"]) {
    const row = screen.container.querySelector(`[data-topbar-tab="${id}"]`)!;
    row.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, clientX: 42, clientY: 12 }));
    expect(native.menu).toHaveBeenLastCalledWith(
      id,
      42,
      12,
      expect.objectContaining({
        others: true,
        below: id === "tab-0",
        in_group: true,
      }),
    );
  }
});

test("a confirmed ungroup does not recreate the group from opener history", async () => {
  recordTabLineage("tab-0", "tab-1");
  groupedTabs();
  const screen = await render(TopBar, { onSelect: vi.fn(), onSettings: vi.fn() });
  expect(getTabParent("tab-1")).toBe("tab-0");
  project(manyTabs().slice(0, 2), "tab-0");
  expect(getTabParent("tab-1")).toBeUndefined();
  expect(screen.container.querySelector(".group-chip")).toBeNull();
});

for (const zone of ["before", "inside", "last", "outside", "self", "address"]) {
  test(`dragging a member to the group boundary: ${zone}`, async () => {
    await page.viewport(1000, 500);
    groupedTabs();
    const screen = await render(TopBar, { onSelect: vi.fn(), onSettings: vi.fn() });
    await frames();
    const chip = screen.container.querySelector(".group-chip")!.getBoundingClientRect();
    const row = screen.container.querySelector('[data-topbar-tab="tab-0"]')!;
    const from = row.getBoundingClientRect();
    const last = screen.container
      .querySelector('[data-topbar-tab="tab-1"]')!
      .getBoundingClientRect();
    const x = {
      before: chip.left + 3,
      inside: chip.left + chip.width / 2,
      last: last.right - 28,
      outside: last.right - 3,
      self: from.left + 65,
      address: last.left + 5,
    }[zone]!;
    for (const type of ["pointerdown", "pointermove", "pointerup"]) {
      row.dispatchEvent(
        new PointerEvent(type, {
          bubbles: true,
          pointerId: 1,
          button: 0,
          isPrimary: true,
          clientX: type === "pointerdown" ? from.left + 30 : x,
          clientY: from.top + (zone === "address" && type !== "pointerdown" ? 48 : 15),
        }),
      );
      flushSync();
    }
    if (zone === "self" || zone === "address") {
      expect(native.move).not.toHaveBeenCalled();
      expect(native.run.mock.calls.some(([id]) => id.startsWith("tab.groupAdd="))).toBe(false);
    } else if (zone === "inside" || zone === "last") {
      expect(native.run).toHaveBeenCalledWith("tab.groupAdd=tab-0|folder");
      expect(native.move).not.toHaveBeenCalled();
    } else {
      expect(native.move).toHaveBeenCalledWith("tab-0", false, zone === "before" ? "folder" : null);
    }
  });
}

test("horizontal dragging submits a reorder without duplicating presentation sentinels", async () => {
  await page.viewport(900, 500);
  project(manyTabs(), "tab-0");
  const screen = await render(TopBar, { onSelect: vi.fn(), onSettings: vi.fn() });
  await frames();
  const row = screen.container.querySelector<HTMLElement>('[data-topbar-tab="tab-0"]')!;
  const from = row.getBoundingClientRect();
  const to = screen.container.querySelector('[data-topbar-tab="tab-2"]')!.getBoundingClientRect();
  const init = { bubbles: true, pointerId: 1, button: 0, isPrimary: true };
  row.dispatchEvent(
    new PointerEvent("pointerdown", { ...init, clientX: from.left + 25, clientY: from.top + 16 }),
  );
  row.dispatchEvent(
    new PointerEvent("pointermove", { ...init, clientX: to.left + 10, clientY: to.top + 16 }),
  );
  flushSync();
  expect(screen.container.querySelectorAll('[data-zephium-tab-id="tab-0"]')).toHaveLength(1);
  row.dispatchEvent(
    new PointerEvent("pointerup", { ...init, clientX: to.left + 10, clientY: to.top + 16 }),
  );
  await expect.poll(() => native.move.mock.calls).toEqual([["tab-0", false, "tab-2"]]);
  expect(tabs.activeId()).toBe("tab-0");
});

test("resizing keeps the active tab's controls reachable and its marker and keyboard focus visible", async () => {
  await page.viewport(1280, 500);
  project(manyTabs(), "tab-0");
  const screen = await render(TopBar, { onSelect: vi.fn(), onSettings: vi.fn() });
  const active = screen.container.querySelector<HTMLElement>('[data-topbar-tab="tab-0"]')!;
  for (const width of [1280, 480, 800]) {
    await page.viewport(width, 500);
    await frames();
    expect(active.querySelector(".tab-audio")).not.toBeNull();
    const control = active.querySelector<HTMLButtonElement>(".tab-close")!;
    control.focus();
    await userEvent.keyboard("{Tab}{Shift>}{Tab}{/Shift}");
    expect(document.activeElement).toBe(control);
    expect(getComputedStyle(control).outlineStyle).toBe("solid");
    const rect = control.getBoundingClientRect();
    expect(
      document
        .elementFromPoint(rect.left + rect.width / 2, rect.top + rect.height / 2)
        ?.closest("button"),
    ).toBe(control);
    const marker = getComputedStyle(active, "::after");
    expect(marker.height).toBe("3px");
    expect(marker.backgroundColor).not.toBe("rgba(0, 0, 0, 0)");
    if (window.matchMedia("(forced-colors: active)").matches) {
      expect(getComputedStyle(active).outlineStyle).toBe("solid");
      expect(getComputedStyle(active).outlineOffset).toBe("-2px");
      expect(marker.forcedColorAdjust).toBe("none");
    }
    if (window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
      expect(Number.parseFloat(getComputedStyle(active).transitionDuration)).toBeLessThan(0.001);
    }
  }
});

for (const direction of ["ltr", "rtl"]) {
  test(`${direction}: selection reveals the active tab; background insertion preserves focus and scroll`, async () => {
    await page.viewport(800, 500);
    document.documentElement.dir = direction;
    const all = manyTabs();
    project(all, "tab-0");
    const screen = await render(TopBar, { onSelect: vi.fn(), onSettings: vi.fn() });
    await frames();
    const strip = screen.container.querySelector<HTMLElement>(".tab-strip")!;
    project(all, "tab-30");
    await frames();
    const active = strip.querySelector<HTMLElement>('[data-topbar-tab="tab-30"]')!;
    const bounds = strip.getBoundingClientRect();
    expect(active.getBoundingClientRect().left).toBeGreaterThanOrEqual(bounds.left - 1);
    expect(active.getBoundingClientRect().right).toBeLessThanOrEqual(bounds.right + 1);
    active.querySelector<HTMLButtonElement>(".tab-close")!.focus();
    await frames();
    const focus = document.activeElement;
    const offset = strip.scrollLeft;
    all.push(
      tabFixture({ id: "background", title: "Background", url: "https://background.example/" }),
    );
    project(all, "tab-30");
    await frames();
    expect(tabs.activeId()).toBe("tab-30");
    expect(document.activeElement).toBe(focus);
    expect(strip.scrollLeft).toBe(offset);
    expect(strip.querySelectorAll('[data-zephium-tab-id="background"]')).toHaveLength(1);
  });
}

test("few tabs share equal width without scroll arrows", async () => {
  await page.viewport(1280, 500);
  const few = [
    tabFixture({ id: "t1", title: "Alpha Docs", url: "https://alpha.example/" }),
    tabFixture({ id: "t2", title: "Beta Board", url: "https://beta.example/" }),
    tabFixture({ id: "t3", title: "Gamma Music", url: "https://gamma.example/" }),
  ];
  project(few, "t1");
  const screen = await render(TopBar, { onSelect: vi.fn(), onSettings: vi.fn() });
  await frames();
  expect(screen.container.querySelectorAll(".strip-arrow")).toHaveLength(0);
  const widths = Array.from(screen.container.querySelectorAll<HTMLElement>(".strip-tab")).map(
    (el) => Math.round(el.getBoundingClientRect().width),
  );
  expect(widths).toEqual([widths[0], widths[0], widths[0]]);
});
