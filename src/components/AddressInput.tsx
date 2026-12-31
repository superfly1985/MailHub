// 收件人输入框：已经确认的地址显示成一个个标签，输入时从通讯录联想。

import { X } from "lucide-react";
import { useId, useState, type KeyboardEvent } from "react";

import { cn } from "../lib/cn";
import { useSuggestions } from "../lib/queries";
import type { Addr } from "../lib/types";

/** 支持 `张三 <a@b.com>`、`a@b.com` 两种写法 */
export function parseAddress(raw: string): Addr | null {
  const s = raw.trim().replace(/[,;，；]+$/, "").trim();
  if (!s) return null;
  const m = /^(.*?)<([^>]+)>$/.exec(s);
  if (m) return { name: m[1].replace(/^"|"$/g, "").trim(), email: m[2].trim() };
  return { name: "", email: s };
}

export function AddressInput({
  id,
  value,
  onChange,
  placeholder,
  autoFocus,
  className,
}: {
  id?: string;
  value: Addr[];
  onChange: (v: Addr[]) => void;
  placeholder: string;
  autoFocus?: boolean;
  className?: string;
}) {
  const generatedId = useId();
  const inputId = id ?? generatedId;
  const listId = `${inputId}-list`;
  const [text, setText] = useState("");
  const [typing, setTyping] = useState(false);
  const [active, setActive] = useState(0);
  const { data: suggestions } = useSuggestions(text);
  const list = typing && text.trim() ? (suggestions ?? []).filter((c) => !value.some((v) => v.email === c.email)) : [];
  const activeIndex = Math.min(active, Math.max(0, list.length - 1));

  const commit = (raw: string) => {
    const addr = parseAddress(raw);
    if (addr && !value.some((v) => v.email.toLowerCase() === addr.email.toLowerCase())) onChange([...value, addr]);
    setText("");
    setTyping(false);
  };

  const onKey = (e: KeyboardEvent<HTMLInputElement>) => {
    // 输入法正在选字时的回车不当作确认
    if (e.nativeEvent.isComposing) return;
    if (list.length > 0) {
      if (e.key === "ArrowDown") {
        e.preventDefault();
        setActive((a) => Math.min(a + 1, list.length - 1));
        return;
      }
      if (e.key === "ArrowUp") {
        e.preventDefault();
        setActive((a) => Math.max(a - 1, 0));
        return;
      }
      if (e.key === "Enter" || e.key === "Tab") {
        e.preventDefault();
        const c = list[activeIndex];
        if (!c) return;
        onChange([...value, { name: c.name, email: c.email }]);
        setText("");
        setTyping(false);
        return;
      }
    }
    if (e.key === "Enter" || e.key === "Tab" || e.key === "," || e.key === ";" || e.key === "，") {
      if (text.trim()) {
        e.preventDefault();
        commit(text);
      }
      return;
    }
    if (e.key === "Backspace" && !text && value.length) onChange(value.slice(0, -1));
    if (e.key === "Escape") setTyping(false);
  };

  return (
    <div className={cn("relative", className)}>
      <div
        className="flex min-h-8 flex-wrap items-center gap-1 rounded-md border border-line bg-surface px-1.5 py-1 focus-within:border-accent focus-within:ring-2 focus-within:ring-accent/20"
        onClick={() => document.getElementById(inputId)?.focus()}
      >
        {value.map((a, i) => (
          <span
            key={`${a.email}-${i}`}
            className="flex max-w-full items-center gap-1 rounded bg-accent-soft py-px pl-2 pr-0.5 text-[0.929rem] text-accent-fg"
          >
            <span className="truncate" title={a.email}>
              {a.name || a.email}
            </span>
            <button
              type="button"
              aria-label={`移除 ${a.email}`}
              onClick={(e) => {
                e.stopPropagation();
                onChange(value.filter((_, k) => k !== i));
              }}
              className="flex h-4 w-4 items-center justify-center rounded-full hover:bg-accent/15"
            >
              <X className="h-3 w-3" />
            </button>
          </span>
        ))}
        <input
          id={inputId}
          value={text}
          autoFocus={autoFocus}
          role="combobox"
          aria-autocomplete="list"
          aria-expanded={list.length > 0}
          aria-controls={list.length > 0 ? listId : undefined}
          aria-activedescendant={list.length > 0 ? `${listId}-${activeIndex}` : undefined}
          aria-haspopup="listbox"
          autoComplete="off"
          spellCheck={false}
          placeholder={value.length ? "" : placeholder}
          onChange={(e) => {
            setText(e.target.value);
            setTyping(true);
            setActive(0);
          }}
          onKeyDown={onKey}
          onBlur={() => {
            // 停一下再提交，给联想列表的点击留出时间
            window.setTimeout(() => {
              setTyping(false);
              if (text.trim()) commit(text);
            }, 120);
          }}
          className="min-w-40 flex-1 bg-transparent px-1 py-0.5 text-[0.929rem] outline-none placeholder:text-fg-3"
        />
      </div>
      {list.length > 0 && (
        <div
          id={listId}
          role="listbox"
          aria-label="联系人建议"
          className="animate-rise absolute z-30 mt-1 max-h-64 w-full overflow-y-auto rounded-lg border border-line bg-surface p-1 shadow-lg"
        >
          {list.map((c, i) => (
            <button
              key={c.id}
              id={`${listId}-${i}`}
              type="button"
              role="option"
              aria-selected={i === activeIndex}
              onMouseDown={(e) => e.preventDefault()}
              onMouseEnter={() => setActive(i)}
              onClick={() => {
                onChange([...value, { name: c.name, email: c.email }]);
                setText("");
                setTyping(false);
              }}
              className={`flex w-full items-center gap-2 rounded-md px-2.5 py-1.5 text-left text-[0.929rem] ${
                i === activeIndex ? "bg-accent-soft" : "hover:bg-surface-2"
              }`}
            >
              <span className="truncate font-medium">{c.name || c.email}</span>
              {c.name && <span className="ml-auto truncate text-xs text-fg-3">{c.email}</span>}
            </button>
          ))}
        </div>
      )}
    </div>
  );
}


