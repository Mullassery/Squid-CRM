"use client";

import { useEffect, useId, useRef, useState } from "react";
import Link from "next/link";
import { crm, displayValue, localInput, recordHref, type CrmField, type Labels, type Money } from "@/lib/crm";
import { useLookups } from "@/hooks/useLookups";
import { useAsyncData } from "@/hooks/useAsyncData";
import { Badge } from "./ui";
import { Icon } from "./icons";
import type { JsonObject, JsonValue } from "@/lib/types";

const tones: Record<string, "success" | "warning" | "danger" | "accent"> = {
  DONE: "success", CUSTOMER: "success", WON: "success", CONVERTED: "success", QUALIFIED: "success",
  IN_PROGRESS: "warning", TODO: "accent", NEW: "accent", CONTACTED: "warning", PROSPECT: "accent",
  HIGH: "danger", MEDIUM: "warning", UNQUALIFIED: "danger", LOST: "danger",
};

/** A value as shown in tables and on records. */
export function FieldValue({ field, value, labels }: { field: CrmField; value: unknown; labels?: Labels }) {
  const text = displayValue(field, value, labels);
  if (!text) return <span className="faint">—</span>;
  if (field.kind === "select") return <Badge tone={tones[String(value)]}>{text}</Badge>;
  if (field.kind === "relation" && !["member", "pipeline", "stage"].includes(field.relation ?? "")) {
    return <Link className="text-link" href={recordHref(field.relation ?? "", String(value))}>{text}</Link>;
  }
  if (field.key === "email") return <a className="text-link" href={`mailto:${text}`}>{text}</a>;
  if (field.key === "phone") return <a className="text-link" href={`tel:${text.replace(/[^+\d]/g, "")}`}>{text}</a>;
  if (["website", "linkedin"].includes(field.key)) {
    const href = /^https?:\/\//i.test(text) ? text : `https://${text}`;
    return <a className="text-link" href={href} target="_blank" rel="noreferrer noopener">{text.replace(/^https?:\/\/(www\.)?/i, "")}</a>;
  }
  return <span className={field.kind === "number" || field.kind === "money" ? "numeric" : undefined}>{text}</span>;
}

/** Find a record by name; the server does the searching. */
export function RecordPicker({
  object, value, label, onChange, id, placeholder, autoFocus,
}: {
  object: string;
  value: string;
  label?: string;
  onChange: (id: string, title: string) => void;
  id?: string;
  placeholder?: string;
  autoFocus?: boolean;
}) {
  const [text, setText] = useState<string | null>(null);
  const [chosen, setChosen] = useState<{ id: string; title: string } | null>(null);
  const [active, setActive] = useState(0);
  const [wanted, setWanted] = useState("");
  const listId = useId();
  const box = useRef<HTMLDivElement>(null);
  const open = text !== null;

  useEffect(() => {
    const timer = setTimeout(() => setWanted(text ?? ""), 200);
    return () => clearTimeout(timer);
  }, [text]);
  const { data, loading, error } = useAsyncData(
    async () => (open ? (await crm.query(object, { search: wanted || undefined, columns: [], limit: 8 })).records : null),
    [object, wanted, open],
  );
  const { data: named } = useAsyncData(
    async () => (value && !label && chosen?.id !== value ? (await crm.record(object, value)).title : null),
    [object, value, label],
  );
  const shown = chosen?.id === value ? chosen.title : (label ?? named ?? (value ? "…" : ""));
  const options = data ?? [];

  function pick(option?: { id: string; title: string }) {
    if (!option) return;
    setChosen(option);
    setText(null);
    onChange(option.id, option.title);
  }

  return (
    <div className="picker" ref={box} onBlur={(e) => !box.current?.contains(e.relatedTarget) && setText(null)}>
      <input
        id={id}
        className="input"
        role="combobox"
        aria-expanded={open}
        aria-controls={listId}
        aria-autocomplete="list"
        autoComplete="off"
        autoFocus={autoFocus}
        placeholder={placeholder ?? "Search…"}
        value={text ?? (value ? shown : "")}
        onFocus={() => setText("")}
        onChange={(e) => { setText(e.target.value); setActive(0); }}
        onKeyDown={(e) => {
          if (!open) return;
          if (e.key === "ArrowDown") { e.preventDefault(); setActive((i) => Math.min(i + 1, options.length - 1)); }
          if (e.key === "ArrowUp") { e.preventDefault(); setActive((i) => Math.max(i - 1, 0)); }
          if (e.key === "Enter") { e.preventDefault(); pick(options[active]); }
          if (e.key === "Escape") { e.stopPropagation(); setText(null); }
        }}
      />
      {value && !open ? (
        <button type="button" className="icon-btn picker-clear" aria-label="Clear" onClick={() => onChange("", "")}>
          <Icon name="close" size={14} />
        </button>
      ) : null}
      {open ? (
        <ul className="picker-list" role="listbox" id={listId}>
          {options.map((option, i) => (
            <li key={option.id} role="option" aria-selected={i === active} className={i === active ? "active" : undefined}
              onMouseDown={(e) => { e.preventDefault(); pick(option); }} onMouseEnter={() => setActive(i)}>
              {option.title}
            </li>
          ))}
          {!options.length ? <li className="muted">{error ?? (loading || !data ? "Searching…" : "Nothing found")}</li> : null}
        </ul>
      ) : null}
    </div>
  );
}

export function useMemberOptions() {
  const { options } = useLookups();
  return options.member;
}

/** Value of an input, as the API takes it. `null` clears the field. */
export type InputValue = JsonValue;

export function FieldInput({
  field, value, label, onChange, id, autoFocus,
}: {
  field: CrmField;
  value: unknown;
  label?: string;
  onChange: (value: InputValue) => void;
  id?: string;
  autoFocus?: boolean;
}) {
  const members = useMemberOptions();
  const text = value === null || value === undefined ? "" : String(value);
  const common = { id, autoFocus };
  switch (field.kind) {
    case "boolean":
      return (
        <select {...common} className="select" value={text} onChange={(e) => onChange(e.target.value === "" ? null : e.target.value === "true")}>
          <option value="">Not set</option>
          <option value="true">Yes</option>
          <option value="false">No</option>
        </select>
      );
    case "select":
      return (
        <select {...common} className="select" value={text} onChange={(e) => onChange(e.target.value || null)}>
          <option value="">Not set</option>
          {field.options?.filter((o) => !(field.key === "status" && o.value === "CONVERTED" && text !== "CONVERTED"))
            .map((o) => <option key={o.value} value={o.value}>{o.label}</option>)}
        </select>
      );
    case "relation":
      if (field.relation === "member") {
        return (
          <select {...common} className="select" value={text} onChange={(e) => onChange(e.target.value || null)}>
            <option value="">Nobody</option>
            {members.map((o) => <option key={o.value} value={o.value}>{o.label}</option>)}
          </select>
        );
      }
      return <RecordPicker {...common} object={field.relation ?? ""} value={text} label={label} onChange={(v) => onChange(v || null)} />;
    case "date":
      // Only deadlines have a time of day.
      return field.key === "dueAt" ? (
        <input {...common} type="datetime-local" className="input" value={localInput(value)}
          onChange={(e) => onChange(e.target.value ? new Date(e.target.value).toISOString() : null)} />
      ) : (
        <input {...common} type="date" className="input" value={text.slice(0, 10)} onChange={(e) => onChange(e.target.value || null)} />
      );
    case "money":
      return <MoneyInput {...common} value={value as Money | null} onChange={onChange} />;
    case "number":
      return <input {...common} type="number" step="any" className="input" value={text} onChange={(e) => onChange(e.target.value === "" ? null : Number(e.target.value))} />;
    default:
      return ["body", "description"].includes(field.key) ? (
        <textarea {...common} className="textarea" value={text} onChange={(e) => onChange(e.target.value)} />
      ) : (
        <input {...common} className="input" type={field.key === "email" ? "email" : field.key === "phone" ? "tel" : "text"} value={text} onChange={(e) => onChange(e.target.value)} />
      );
  }
}

function MoneyInput({ value, onChange, id, autoFocus }: {
  value: Money | null | undefined; onChange: (value: InputValue) => void; id?: string; autoFocus?: boolean;
}) {
  const [amount, setAmount] = useState(value?.amountMicros == null ? "" : String(value.amountMicros / 1_000_000));
  const [currency, setCurrency] = useState(value?.currencyCode || "USD");
  function send(nextAmount: string, nextCurrency: string) {
    setAmount(nextAmount);
    setCurrency(nextCurrency);
    onChange(nextAmount === "" ? null : ({ amountMicros: Math.round(Number(nextAmount) * 1_000_000), currencyCode: nextCurrency } as JsonObject));
  }
  return (
    <div className="money-input">
      <input id={id} autoFocus={autoFocus} type="number" step="any" min="0" className="input" value={amount} onChange={(e) => send(e.target.value, currency)} />
      <input className="input" aria-label="Currency" maxLength={3} value={currency} onChange={(e) => send(amount, e.target.value.toUpperCase())} />
    </div>
  );
}
