import { useEffect, useRef, useState } from "react";
import {
  commandsOf,
  isCommand,
  menuGroups,
  mnemonicMenu,
  moveIndex,
  moveMenu,
} from "./menu-model";

export type MenuBarProps = {
  onCommand: (command: string) => void;
};

/**
 * The application menu, drawn in the header next to the product name. It replaces the
 * native menu row; the native title bar keeps the window behaviour.
 *
 * Mouse: click opens a menu, moving over another one switches to it. Keyboard: F10 or a
 * lone Alt focuses the bar, Alt+letter opens a menu, arrows move, Enter chooses, Escape
 * closes. Pointer clicks never take focus, so editing commands still apply to the editor
 * the user was in.
 */
export default function MenuBar({ onCommand }: MenuBarProps) {
  const [open, setOpen] = useState(-1),
    [item, setItem] = useState(-1),
    [barFocus, setBarFocus] = useState(-1);
  const root = useRef<HTMLDivElement>(null);
  const returnFocus = useRef<HTMLElement | null>(null);
  const altAlone = useRef(false);
  const state = useRef({ open, item, barFocus });
  state.current = { open, item, barFocus };

  function close(restore = true) {
    setOpen(-1);
    setItem(-1);
    setBarFocus(-1);
    if (restore && returnFocus.current?.isConnected) returnFocus.current.focus();
    returnFocus.current = null;
  }
  function remember() {
    const current = document.activeElement as HTMLElement | null;
    if (current && !root.current?.contains(current))
      returnFocus.current = current;
  }
  function openMenu(index: number, firstItem = false) {
    remember();
    setOpen(index);
    setBarFocus(index);
    setItem(firstItem ? 0 : -1);
  }
  function choose(command: string) {
    // Give focus back first: cut, copy, paste and undo act on the focused editor.
    close(true);
    onCommand(command);
  }

  useEffect(() => {
    const keydown = (event: KeyboardEvent) => {
      const current = state.current;
      const active = current.open >= 0 || current.barFocus >= 0;
      if (event.key === "Alt" && !event.ctrlKey && !event.repeat) {
        altAlone.current = true;
        return;
      }
      altAlone.current = false;
      const mnemonic = mnemonicMenu(event);
      if (mnemonic >= 0) {
        event.preventDefault();
        openMenu(mnemonic, true);
        return;
      }
      if (event.key === "F10" && !event.ctrlKey && !event.altKey) {
        event.preventDefault();
        if (active) close();
        else {
          remember();
          setBarFocus(0);
        }
        return;
      }
      if (!active) return;
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        if (current.open >= 0 && current.barFocus >= 0) {
          setOpen(-1);
          setItem(-1);
        } else close();
        return;
      }
      if (event.key === "Tab") {
        event.preventDefault();
        event.stopPropagation();
        close();
        return;
      }
      const menu = current.open >= 0 ? current.open : current.barFocus;
      if (event.key === "ArrowLeft" || event.key === "ArrowRight") {
        event.preventDefault();
        event.stopPropagation();
        const next = moveMenu(menuGroups.length, menu, event.key);
        setBarFocus(next);
        if (current.open >= 0) {
          setOpen(next);
          setItem(0);
        }
        return;
      }
      const commands = commandsOf(menuGroups[menu]);
      if (["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) {
        event.preventDefault();
        event.stopPropagation();
        if (current.open < 0) {
          setOpen(menu);
          setItem(event.key === "ArrowUp" ? commands.length - 1 : 0);
        } else setItem(moveIndex(commands.length, current.item, event.key));
        return;
      }
      if (event.key === "Enter" || event.key === " ") {
        event.preventDefault();
        event.stopPropagation();
        if (current.open < 0) {
          setOpen(menu);
          setItem(0);
        } else if (commands[current.item]) choose(commands[current.item].id);
        return;
      }
      // A letter chooses the first command of the open menu that starts with it.
      if (current.open >= 0 && event.key.length === 1 && !event.ctrlKey) {
        const typed = event.key.toLowerCase();
        const found = commands.findIndex((command) =>
          command.label.toLowerCase().startsWith(typed),
        );
        event.stopPropagation();
        if (found >= 0) {
          event.preventDefault();
          setItem(found);
        }
      }
    };
    const keyup = (event: KeyboardEvent) => {
      if (event.key !== "Alt" || !altAlone.current) return;
      altAlone.current = false;
      event.preventDefault();
      const current = state.current;
      if (current.open >= 0 || current.barFocus >= 0) close();
      else {
        remember();
        setBarFocus(0);
      }
    };
    const pointer = (event: PointerEvent) => {
      const current = state.current;
      if (
        (current.open >= 0 || current.barFocus >= 0) &&
        !root.current?.contains(event.target as Node)
      )
        close(false);
    };
    const blur = () => {
      altAlone.current = false;
      const current = state.current;
      if (current.open >= 0 || current.barFocus >= 0) close(false);
    };
    window.addEventListener("keydown", keydown, true);
    window.addEventListener("keyup", keyup, true);
    window.addEventListener("pointerdown", pointer, true);
    window.addEventListener("blur", blur);
    return () => {
      window.removeEventListener("keydown", keydown, true);
      window.removeEventListener("keyup", keyup, true);
      window.removeEventListener("pointerdown", pointer, true);
      window.removeEventListener("blur", blur);
    };
  }, []);

  // Keyboard users see and hear where they are: focus follows the highlighted element.
  useEffect(() => {
    if (barFocus < 0 && open < 0) return;
    const selector =
      open >= 0 && item >= 0
        ? `[data-menu="${open}"] [data-item="${item}"]`
        : `[data-bar="${barFocus >= 0 ? barFocus : open}"]`;
    root.current?.querySelector<HTMLElement>(selector)?.focus();
  }, [open, item, barFocus]);

  return (
    <div className="menu-bar" role="menubar" aria-label="应用菜单" ref={root}>
      {menuGroups.map((group, index) => {
        let command = -1;
        return (
          <div className="menu-bar-group" key={group.id}>
            <button
              type="button"
              role="menuitem"
              aria-haspopup="menu"
              aria-expanded={open === index}
              aria-keyshortcuts={"Alt+" + group.mnemonic.toUpperCase()}
              data-bar={index}
              tabIndex={-1}
              className={
                open === index || barFocus === index ? "active" : undefined
              }
              onMouseDown={(event) => event.preventDefault()}
              onClick={() => (open === index ? close() : openMenu(index))}
              onMouseEnter={() => {
                if (open >= 0 && open !== index) openMenu(index);
              }}
            >
              {group.label}
              <span className="menu-mnemonic">
                ({group.mnemonic.toUpperCase()})
              </span>
            </button>
            {open === index && (
              <div
                className="menu-popup"
                role="menu"
                aria-label={group.label}
                data-menu={index}
              >
                {group.entries.map((entry, position) => {
                  if (!isCommand(entry))
                    return (
                      <div
                        key={"line-" + position}
                        role="separator"
                        className="menu-separator"
                      />
                    );
                  command += 1;
                  const current = command;
                  return (
                    <button
                      type="button"
                      role="menuitem"
                      key={entry.id}
                      data-item={current}
                      tabIndex={-1}
                      className={item === current ? "active" : undefined}
                      aria-keyshortcuts={entry.shortcut}
                      onMouseDown={(event) => event.preventDefault()}
                      onMouseEnter={() => setItem(current)}
                      onClick={() => choose(entry.id)}
                    >
                      <span>{entry.label}</span>
                      {entry.shortcut && <kbd>{entry.shortcut}</kbd>}
                    </button>
                  );
                })}
              </div>
            )}
          </div>
        );
      })}
    </div>
  );
}
