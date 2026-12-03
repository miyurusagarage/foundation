import { useCallback, useEffect, useId, useLayoutEffect, useRef, useState, type CSSProperties, type KeyboardEvent as ReactKeyboardEvent } from "react";
import { createPortal } from "react-dom";
import { Icon } from "./Icons";

export type DropdownOption = { value: string; label: string; disabled?: boolean; hint?: string };

// Custom listbox replacing native <select>: the native option menu can't be themed,
// so the whole control — trigger and menu — is drawn here. Keyboard + ARIA follow the
// listbox pattern; focus stays on the trigger and drives an active-descendant.
export function Dropdown({ value, onChange, options, id, ariaLabel, disabled, placeholder, className }: {
  value: string;
  onChange: (value: string) => void;
  options: DropdownOption[];
  id?: string;
  ariaLabel?: string;
  disabled?: boolean;
  placeholder?: string;
  className?: string;
}) {
  const [open, setOpen] = useState(false);
  const [activeIndex, setActiveIndex] = useState(-1);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const [menuStyle, setMenuStyle] = useState<CSSProperties>({});
  const generatedId = useId();
  const listId = id ?? `dropdown-${generatedId.replace(/:/g, "")}`;

  const selected = options.find((option) => option.value === value);
  const selectable = options.map((option, index) => (option.disabled ? -1 : index)).filter((index) => index >= 0);

  const place = useCallback(() => {
    const trigger = triggerRef.current;
    if (!trigger) return;
    const rect = trigger.getBoundingClientRect();
    const gap = 4;
    const wanted = Math.min(264, options.length * 34 + 8);
    const below = window.innerHeight - rect.bottom - gap;
    const above = rect.top - gap;
    const openUp = below < wanted && above > below;
    setMenuStyle({
      position: "fixed",
      left: Math.round(Math.min(rect.left, window.innerWidth - Math.max(rect.width, 180) - 8)),
      minWidth: Math.round(rect.width),
      maxWidth: Math.max(Math.round(rect.width), 320),
      maxHeight: Math.round((openUp ? above : below) - 4),
      ...(openUp ? { bottom: Math.round(window.innerHeight - rect.top + gap) } : { top: Math.round(rect.bottom + gap) })
    });
  }, [options.length]);

  useLayoutEffect(() => { if (open) place(); }, [open, place]);

  useEffect(() => {
    if (!open) return;
    const onPointerDown = (event: MouseEvent) => {
      if (triggerRef.current?.contains(event.target as Node)) return;
      if (menuRef.current?.contains(event.target as Node)) return;
      setOpen(false);
    };
    const dismiss = () => setOpen(false);
    const dismissOnPageScroll = (event: Event) => {
      if (!menuRef.current?.contains(event.target as Node)) setOpen(false);
    };
    document.addEventListener("mousedown", onPointerDown);
    window.addEventListener("resize", dismiss);
    window.addEventListener("scroll", dismissOnPageScroll, true);
    return () => {
      document.removeEventListener("mousedown", onPointerDown);
      window.removeEventListener("resize", dismiss);
      window.removeEventListener("scroll", dismissOnPageScroll, true);
    };
  }, [open]);

  useEffect(() => {
    if (!open) return;
    const current = options.findIndex((option) => option.value === value);
    setActiveIndex(current >= 0 && !options[current].disabled ? current : (selectable[0] ?? -1));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open]);

  useEffect(() => {
    if (!open || activeIndex < 0) return;
    menuRef.current?.querySelector<HTMLElement>(`[data-index="${activeIndex}"]`)?.scrollIntoView({ block: "nearest" });
  }, [open, activeIndex]);

  const move = (direction: 1 | -1) => {
    if (!selectable.length) return;
    const pos = selectable.indexOf(activeIndex);
    const next = pos < 0
      ? (direction === 1 ? selectable[0] : selectable[selectable.length - 1])
      : selectable[(pos + direction + selectable.length) % selectable.length];
    setActiveIndex(next);
  };

  const choose = (index: number) => {
    const option = options[index];
    if (!option || option.disabled) return;
    onChange(option.value);
    setOpen(false);
    triggerRef.current?.focus();
  };

  const onKeyDown = (event: ReactKeyboardEvent) => {
    if (disabled) return;
    if (!open) {
      if (event.key === "ArrowDown" || event.key === "ArrowUp" || event.key === "Enter" || event.key === " ") {
        event.preventDefault();
        setOpen(true);
      }
      return;
    }
    switch (event.key) {
      case "ArrowDown": event.preventDefault(); move(1); break;
      case "ArrowUp": event.preventDefault(); move(-1); break;
      case "Home": event.preventDefault(); setActiveIndex(selectable[0] ?? -1); break;
      case "End": event.preventDefault(); setActiveIndex(selectable[selectable.length - 1] ?? -1); break;
      case "Enter": case " ": event.preventDefault(); choose(activeIndex); break;
      case "Escape": event.preventDefault(); setOpen(false); triggerRef.current?.focus(); break;
      case "Tab": setOpen(false); break;
    }
  };

  return (
    <div className={className ? `dropdown ${className}` : "dropdown"}>
      <button
        type="button"
        ref={triggerRef}
        id={id}
        className="dropdownTrigger"
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-controls={open ? `${listId}-list` : undefined}
        aria-activedescendant={open && activeIndex >= 0 ? `${listId}-opt-${activeIndex}` : undefined}
        aria-label={ariaLabel}
        disabled={disabled}
        onClick={() => setOpen((value) => !value)}
        onKeyDown={onKeyDown}
      >
        <span className={selected ? "dropdownValue" : "dropdownValue dropdownPlaceholder"}>{selected ? selected.label : (placeholder ?? "Select…")}</span>
        <svg className="dropdownChevron" width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true"><path d="m6 9 6 6 6-6" /></svg>
      </button>
      {/* Portaled so clipped containers (overflow: hidden groups, cards) never cut the menu off. */}
      {open && createPortal(
        <div ref={menuRef} id={`${listId}-list`} className="dropdownMenu" role="listbox" aria-label={ariaLabel} style={menuStyle}>
          {options.map((option, index) => (
            <div
              key={`${option.value}-${index}`}
              id={`${listId}-opt-${index}`}
              data-index={index}
              role="option"
              aria-selected={option.value === value}
              aria-disabled={option.disabled || undefined}
              className={`dropdownOption${index === activeIndex ? " active" : ""}${option.disabled ? " disabled" : ""}`}
              onMouseEnter={() => { if (!option.disabled) setActiveIndex(index); }}
              onMouseDown={(event) => event.preventDefault()}
              onClick={() => choose(index)}
            >
              <span className="dropdownCheck">{option.value === value ? <Icon name="check" /> : null}</span>
              <span className="dropdownOptionLabel">{option.label}{option.hint ? <small>{option.hint}</small> : null}</span>
            </div>
          ))}
        </div>,
        document.body
      )}
    </div>
  );
}
