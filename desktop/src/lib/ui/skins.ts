// Each network's look inside its chats, as the Android app draws it (ui/Skin.kt): its bubbles'
// colours and roundness, its wallpaper. Only colours: the networks' artwork isn't copied.

interface Look {
  /** Our bubbles: one colour or a gradient's colours. */
  mine: string[];
  onMine: string;
  theirs: string;
  onTheirs: string;
  /** The chat's background, when it isn't the window's. */
  wallpaper?: string;
  radius: number;
  /** A small corner on the sender's side of a group's last bubble. */
  tail: boolean;
  tick?: string;
}

const SNAP_RED = "#f23c57";
const SNAP_BLUE = "#0eadff";

const LOOKS: Record<string, { dark: Look; light: Look }> = {
  whatsapp: {
    dark: { mine: ["#134d37"], onMine: "#e9edef", theirs: "#1f2c34", onTheirs: "#e9edef", wallpaper: "#0b141a", radius: 10, tail: true, tick: "#53bdeb" },
    light: { mine: ["#d9fdd3"], onMine: "#111b21", theirs: "#ffffff", onTheirs: "#111b21", wallpaper: "#efeae2", radius: 10, tail: true, tick: "#53bdeb" },
  },
  instagram: {
    dark: { mine: ["#a033ff", "#5c5cff", "#3797f0"], onMine: "#ffffff", theirs: "#262626", onTheirs: "#f5f5f5", radius: 22, tail: false },
    light: { mine: ["#a033ff", "#5c5cff", "#3797f0"], onMine: "#ffffff", theirs: "#efefef", onTheirs: "#0c1014", radius: 22, tail: false },
  },
  messenger: {
    dark: { mine: ["#a334fa", "#0695ff"], onMine: "#ffffff", theirs: "#303030", onTheirs: "#ffffff", radius: 20, tail: false },
    light: { mine: ["#a334fa", "#0695ff"], onMine: "#ffffff", theirs: "#e9e9eb", onTheirs: "#000000", radius: 20, tail: false },
  },
  telegram: {
    dark: { mine: ["#8774e1"], onMine: "#ffffff", theirs: "#212121", onTheirs: "#ffffff", wallpaper: "#0f0f0f", radius: 16, tail: true, tick: "#ffffff" },
    light: { mine: ["#e3fee0"], onMine: "#000000", theirs: "#ffffff", onTheirs: "#000000", wallpaper: "#a6c48a", radius: 16, tail: true, tick: "#4fae4e" },
  },
  signal: {
    dark: { mine: ["#2c6bed"], onMine: "#ffffff", theirs: "#303135", onTheirs: "#e2e2e6", wallpaper: "#121316", radius: 18, tail: false },
    light: { mine: ["#2c6bed"], onMine: "#ffffff", theirs: "#e9e9eb", onTheirs: "#1b1c1f", radius: 18, tail: false },
  },
  discord: {
    dark: { mine: ["#5865f2"], onMine: "#ffffff", theirs: "#26272f", onTheirs: "#f2f3f5", wallpaper: "#1c1d22", radius: 14, tail: false },
    light: { mine: ["#5865f2"], onMine: "#ffffff", theirs: "#e3e5e8", onTheirs: "#060607", radius: 14, tail: false },
  },
  // Snapchat draws no bubbles (Bubble's .snapstyle): these colours mark who wrote.
  snapchat: {
    dark: { mine: [SNAP_RED], onMine: "#ffffff", theirs: SNAP_BLUE, onTheirs: "#ffffff", radius: 4, tail: false },
    light: { mine: [SNAP_RED], onMine: "#ffffff", theirs: SNAP_BLUE, onTheirs: "#ffffff", radius: 4, tail: false },
  },
};

/** The chat's CSS variables for a network's look ("" for Mosaik's own). */
export function skinStyle(network: string, dark: boolean): string {
  const l = LOOKS[network]?.[dark ? "dark" : "light"];
  if (!l) return "";
  const v = [
    `--bubble-out: ${l.mine.length > 1 ? `linear-gradient(135deg, ${l.mine.join(", ")})` : l.mine[0]}`,
    `--bubble-out-text: ${l.onMine}`,
    `--bubble-in: ${l.theirs}`,
    `--bubble-in-text: ${l.onTheirs}`,
    `--r-bubble: ${l.radius}px`,
    `--r-tail: ${l.tail ? 4 : l.radius}px`,
    `--snap-mine: ${SNAP_RED}`,
    `--snap-theirs: ${SNAP_BLUE}`,
  ];
  if (l.tick) v.push(`--tick: ${l.tick}`);
  if (l.wallpaper) v.push(`--chat-bg: ${l.wallpaper}`);
  return v.join("; ");
}
