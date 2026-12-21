import "$styles/global.css";
import { afterEach, expect, test, vi } from "vitest";
import { render } from "vitest-browser-svelte";
import { page } from "vitest/browser";
import type { MediaPlayerView, ProfileView, TabView } from "$shared/ipc/bindings";
import { emitNativeEvent } from "$shared/testing/native-events";
import { revision, tabFixture } from "$shared/testing/fixtures";
import { favicons } from "$domain/favicons";
import { mediaPlayer } from "$domain/media-player";
import { preferences } from "$domain/preferences";
import { surface } from "$domain/surface";
import { tabs } from "$domain/tabs";
import * as sidebar from "$session/sidebar-mode.svelte";
import Shell from "../Shell.svelte";
import { paint, settle } from "./look-bench";

const native = vi.hoisted(() => ({
  player: vi.fn(async () => ({ accepted: true, operation_id: "player" })),
  mute: vi.fn(async () => ({ accepted: true, operation_id: "mute" })),
}));

vi.mock("../WorkWorkspace.svelte", async () => await import("./StageStub.svelte"));
vi.mock("$shared/ipc/bindings", async () => {
  const { mockBindings } = await import("$shared/testing/bindings");
  return mockBindings({
    pagePermissionCardHost: async () => {},
    runCommand: async () => ({ accepted: true, operation_id: null }),
    tabsBootstrap: async () => {},
    sidebarSetHidden: async () => {},
    sidebarPeek: async () => {},
    sidebarSetWidth: async () => {},
    settingSet: async () => ({ accepted: true, operation_id: null }),
    sidebarResize: async () => false,
    sidebarResizeGuide: async () => true,
    settingGet: async () => null,
    keymapEntries: async () => [],
    mediaPlayer: native.player,
    tabSetMuted: native.mute,
    profilesGet: async () => ({ status: "ok", data: roster(null) }),
  });
});

afterEach(() => {
  sidebar.setMode("default");
  mediaPlayer.dispose();
  favicons.dispose();
  surface.dispose();
  tabs.dispose();
  preferences.dispose();
});

function view(over: Partial<MediaPlayerView> = {}): MediaPlayerView {
  return {
    tab_id: "background-music",
    title: "Night Drive",
    artist: "Neon Coast",
    icon: null,
    duration: 200,
    position: 50,
    rate: 1,
    playing: true,
    waiting: false,
    can_pip: true,
    in_pip: false,
    muted: false,
    can_mute: true,
    ...over,
  };
}

const regular: ProfileView = { id: "regular", name: "Personal", kind: "default" };
const incognito: ProfileView = { id: "private-session", name: "Private", kind: "incognito" };
let sequence = 1000;

function roster(privateTabs: number | null, privateShown = false) {
  return {
    current: regular.id,
    private: privateShown,
    private_tabs: privateTabs,
    profiles: [
      { ...regular, avatar: { style: "initials" as const, color: 1, symbol: 0, revision: 0 } },
    ],
  };
}

function emitItems(profile: ProfileView, entries: TabView[] = [], kept: TabView[] = []) {
  emitNativeEvent("itemsChanged", {
    projection_revision: revision(++sequence),
    profile,
    spaces: [],
    active_space_id: null,
    nodes: kept.map((entry) => ({
      id: entry.id,
      parent_id: null,
      section: "favorites",
      kind: { type: "tab", tab_id: entry.id },
    })),
    tabs: [...entries, ...kept],
    active: entries[0]?.id ?? null,
    split_group: null,
  });
}

function emitPlayer(player: MediaPlayerView | null, profile = regular, rev = ++sequence) {
  emitNativeEvent("mediaPlayerChanged", {
    profile_id: profile.id,
    projection_revision: revision(rev),
    player,
  });
}

async function rail(entries: TabView[] = [], kept: TabView[] = []) {
  await tabs.init();
  emitItems(regular, entries, kept);
  await mediaPlayer.init();
  const screen = await render(Shell);
  sidebar.setMode("compact");
  // Paused, so the position is the one native sent and nothing moves.
  emitPlayer(view({ playing: false }));
  await expect
    .poll(() => screen.container.querySelector(".media-disc"), { timeout: 5000 })
    .not.toBeNull();
  await settle();
  const query = <T extends Element>(selector: string) =>
    screen.container.querySelector<T>(selector)!;
  return { screen, query };
}

const box = (element: Element) => element.getBoundingClientRect();
const centre = (element: Element) => {
  const { left, top, width, height } = box(element);
  return { x: left + width / 2, y: top + height / 2 };
};
const near = (actual: number, expected: number) =>
  expect(Math.abs(actual - expected)).toBeLessThan(0.5);

test("the rail's player stands on the column's axis, as big as the profile button, with its icon and ring centred", async () => {
  await page.viewport(900, 640);
  await paint();
  const { query } = await rail();
  const disc = query<HTMLElement>(".media-disc");
  const profile = query<HTMLElement>(".shelf .case");
  const column = query<HTMLElement>(".sidebar-browser-column");

  near(centre(disc).x, centre(column).x);
  near(centre(disc).x, centre(profile).x);
  expect([box(disc).width, box(disc).height]).toEqual([box(profile).width, box(profile).height]);
  expect(box(disc).left).toBeGreaterThan(box(column).left);
  expect(box(disc).right).toBeLessThan(box(column).right);

  // The site's icon sits in the middle of the disc, and so does the ring.
  const icon = query(".media-disc-icon .favicon");
  near(centre(icon).x, centre(disc).x);
  near(centre(icon).y, centre(disc).y);
  const ring = query<SVGSVGElement>(".media-ring");
  expect(box(ring)).toEqual(box(disc));
  const track = query<SVGCircleElement>(".media-ring-track");
  near(centre(track).x, centre(disc).x);
  near(centre(track).y, centre(disc).y);
  near(box(track).width, box(track).height);
  expect(box(track).width).toBeLessThanOrEqual(box(disc).width);
});

test("the ring is one circle, and what has played is drawn clockwise from 12 o'clock", async () => {
  const { query } = await rail();
  const disc = query<HTMLElement>(".media-disc");
  const track = query<SVGCircleElement>(".media-ring-track");
  const fill = query<SVGCircleElement>(".media-ring-fill");
  expect(fill.getAttribute("r")).toBe(track.getAttribute("r"));
  expect(fill.getAttribute("stroke-dasharray")).toBe("25 100");

  const start = fill.getPointAtLength(0);
  const top = new DOMPoint(start.x, start.y).matrixTransform(fill.getScreenCTM()!);
  near(top.x, centre(disc).x);
  near(top.y, box(track).top);
  // A quarter on, it has reached 3 o'clock.
  const quarter = fill.getPointAtLength(fill.getTotalLength() / 4);
  const right = new DOMPoint(quarter.x, quarter.y).matrixTransform(fill.getScreenCTM()!);
  near(right.x, box(track).right);
  near(right.y, centre(disc).y);
});

test("a player with nothing played has no ring fill, not a dot, and a live one has none either", async () => {
  const { screen, query } = await rail();
  emitPlayer(view({ playing: false, position: 0 }));
  await expect.poll(() => query(".media-ring-fill")).toBeNull();
  emitPlayer(view({ playing: false, duration: null }));
  await expect.poll(() => screen.container.querySelectorAll(".media-ring circle").length).toBe(1);
});

test("with kept sites it stands a gap above them, and the profile a gap below the rule", async () => {
  await page.viewport(900, 640);
  const kept = tabFixture({ id: "kept-site" });
  const { query } = await rail([], [kept]);
  const disc = query(".media-disc");
  expect(box(query(".rail-sites")).top - box(disc).bottom).toBe(8);
  const rule = query(".dock-rule");
  expect(box(query(".shelf .case")).top - box(rule).bottom).toBe(8);
});

test("with none kept it stands one gap above the rule, as the profile does below it", async () => {
  await page.viewport(900, 640);
  await surface.init();
  await tabs.init();
  const tab = tabFixture({ projection_revision: revision(++sequence), url: "https://night.example/" });
  const { query } = await rail([tab]);
  const disc = query(".media-disc");
  const rule = query(".dock-rule");
  const profile = query(".shelf .case");
  expect(query<HTMLElement>(".rail-sites").hidden).toBe(true);
  expect(box(rule).top - box(disc).bottom).toBe(8);
  expect(box(profile).top - box(rule).bottom).toBe(8);
  near(centre(rule).x, centre(disc).x);
});

test("it plays or pauses, with a ring on the keyboard", async () => {
  const { screen, query } = await rail();
  const disc = query<HTMLElement>(".media-disc");
  disc.focus({ focusVisible: true } as FocusOptions);
  expect(disc.matches(":focus-visible")).toBe(true);
  expect(getComputedStyle(disc).outlineStyle).toBe("solid");
  await screen.getByRole("button", { name: "Play: Night Drive" }).click();
});

test("independent scope snapshots never show the previous profile's media in private chrome", async () => {
  await page.viewport(600, 430);
  await tabs.init();
  await mediaPlayer.init();
  const normalTab = tabFixture({ id: "normal-front" });
  const normalMedia = tabFixture({ id: "background-music" });
  const privateTab = tabFixture({ id: "private-front" });
  emitItems(regular, [normalTab, normalMedia]);
  const screen = await render(Shell);
  await settle();
  native.player.mockClear();
  native.mute.mockClear();

  emitPlayer(view());
  await expect.element(screen.getByText("Night Drive", { exact: true })).toBeVisible();
  await screen.getByRole("region", { name: "Now playing" }).hover();
  await expect
    .element(screen.getByRole("slider", { name: "Playback position" }))
    .toBeVisible();

  // The profile changes before its independent media projection arrives.
  emitItems(incognito, [privateTab]);
  emitNativeEvent("profilesChanged", roster(1, true));
  await expect.element(screen.getByRole("button", { name: "Close private window" })).toBeVisible();
  expect(screen.container.querySelector(".media-player, .media-disc")).toBeNull();
  expect(mediaPlayer.position(performance.now())).toBe(0);
  mediaPlayer.pause();
  mediaPlayer.setMuted(true);
  expect(native.player).not.toHaveBeenCalled();
  expect(native.mute).not.toHaveBeenCalled();

  const originalRevision = sequence;
  emitPlayer(view({ tab_id: "private-music", title: "Private Test Track" }), incognito);
  await expect.element(screen.getByText("Private Test Track")).toBeVisible();
  // A delayed prior event cannot replace the private card.
  emitPlayer(view(), regular, originalRevision);
  await expect.element(screen.getByText("Private Test Track")).toBeVisible();
  expect(screen.container.textContent).not.toContain("Night Drive");
  const privateBar = screen.container.querySelector(".private-bar")!;
  expect(box(screen.container.querySelector(".media-player")!).bottom).toBeLessThanOrEqual(box(privateBar).top);

  // Native can also publish the returning profile's player before its tabs.
  emitPlayer(view());
  await expect.poll(() => screen.container.querySelector(".media-player")).toBeNull();
  expect(screen.container.textContent).not.toContain("Night Drive");
  emitItems(regular, [normalTab, normalMedia]);
  emitNativeEvent("profilesChanged", roster(1));
  await expect.element(screen.getByText("Night Drive", { exact: true })).toBeVisible();
  expect(native.player).not.toHaveBeenCalled();

  // A null for the entering scope clears the outgoing card before Items,
  // even while the old profile's media tab is still present in the tab list.
  emitPlayer(null, incognito);
  await expect.poll(() => screen.container.querySelector(".media-player")).toBeNull();
  emitItems(incognito, [privateTab]);
  emitNativeEvent("profilesChanged", roster(1, true));
  await expect.element(screen.getByRole("button", { name: "Close private window" })).toBeVisible();
  expect(screen.container.querySelector(".media-player")).toBeNull();
});

test("the return to private aligns at the bottom of the normal dock with or without media", async () => {
  await page.viewport(600, 340);
  await tabs.init();
  await mediaPlayer.init();
  emitItems(regular);
  const screen = await render(Shell);
  await settle();
  const column = screen.container.querySelector(".sidebar-browser-column")!;
  const dock = screen.container.querySelector("footer.dock")!;
  const buttons = dock.querySelector(".dock-base-grid")!;
  expect(screen.container.querySelector(".private-return")).toBeNull();

  emitNativeEvent("profilesChanged", roster(1));
  await expect.element(screen.getByRole("button", { name: "Back to private window. Open tabs: 1" })).toBeVisible();
  const button = dock.querySelector(".private-return")!;
  expect(dock.lastElementChild).toBe(button);
  expect(getComputedStyle(button).position).toBe("static");
  near(box(dock).bottom, box(column).bottom);
  expect(box(button).top - box(buttons).bottom).toBeLessThanOrEqual(8);
  expect(box(button).top).toBeGreaterThanOrEqual(box(buttons).bottom);

  emitPlayer(view({ playing: false }));
  await expect.element(screen.getByText("Night Drive", { exact: true })).toBeVisible();
  await settle();
  expect(box(screen.container.querySelector(".media-player")!).bottom).toBeLessThanOrEqual(box(button).top);
  near(box(dock).bottom, box(column).bottom);
  emitNativeEvent("profilesChanged", roster(null));
  await expect.poll(() => dock.querySelector(".private-return")).toBeNull();
  near(box(dock).bottom, box(column).bottom);
});
