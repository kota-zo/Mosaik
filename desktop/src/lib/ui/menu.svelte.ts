// One context menu for the whole app (right click on a chat, a message…).

export interface MenuItem {
  label: string;
  action?: () => void;
  danger?: boolean;
  disabled?: boolean;
  /** A row of emoji instead of a label (quick reactions). */
  emojis?: { list: string[]; pick: (e: string) => void };
  separator?: boolean;
  icon?: any;
  /** A list's choice: a tick in front of the one picked (lists drawn by ui/Select). */
  checked?: boolean;
}

export const menu = $state<{ open: boolean; x: number; y: number; items: MenuItem[]; minWidth: number; owner: string }>({
  open: false,
  x: 0,
  y: 0,
  items: [],
  minWidth: 0,
  owner: "",
});

export function openMenu(e: MouseEvent, items: MenuItem[]) {
  e.preventDefault();
  e.stopPropagation();
  menu.items = items;
  menu.x = e.clientX;
  menu.y = e.clientY;
  menu.minWidth = 0;
  menu.owner = "";
  menu.open = true;
}

/** A menu under an element (a list's button), at least as wide as it. */
export function openMenuUnder(el: HTMLElement, items: MenuItem[], owner: string) {
  const r = el.getBoundingClientRect();
  menu.items = items;
  menu.x = r.left;
  menu.y = r.bottom + 4;
  menu.minWidth = r.width;
  menu.owner = owner;
  menu.open = true;
}

export function closeMenu() {
  menu.open = false;
  menu.owner = "";
}
