"use client";

import { useEffect, useRef, useState } from "react";
import { useRouter } from "next/navigation";
import { gql, queries } from "@/lib/graphql";
import { crm, objectInfo, recordHref } from "@/lib/crm";
import { useAsyncData } from "@/hooks/useAsyncData";
import { useCrm } from "@/hooks/useCrm";
import type { SearchResult } from "@/lib/types";
import { Icon, type IconName } from "./icons";

interface Hit {
  href: string;
  label: string;
  detail: string;
  icon: IconName;
}

/** Finds records and pages from anywhere; ⌘K or Ctrl+K puts the cursor here. */
export function CommandSearch({ pages }: { pages: { href: string; label: string }[] }) {
  const router = useRouter();
  const { config, recent } = useCrm();
  const [text, setText] = useState("");
  const [wanted, setWanted] = useState("");
  const [open, setOpen] = useState(false);
  const [active, setActive] = useState(0);
  const input = useRef<HTMLInputElement>(null);
  const box = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        input.current?.focus();
      }
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, []);
  useEffect(() => {
    const timer = setTimeout(() => setWanted(text.trim()), 200);
    return () => clearTimeout(timer);
  }, [text]);

  const { data, loading, error } = useAsyncData(async () => {
    if (wanted.length < 2) return null;
    const [found, leads] = await Promise.all([
      gql<{ search: SearchResult }>(queries.search, { q: wanted, limit: 12 }),
      config.leads ? crm.query("lead", { search: wanted, columns: ["companyName"], limit: 5 }) : null,
    ]);
    return {
      wanted,
      hits: [
        ...found.search.edges.map(({ node }): Hit => ({
          href: recordHref(node.objectNameSingular, node.recordId), label: node.label, detail: node.objectLabelSingular,
          icon: objectInfo(node.objectNameSingular)?.icon ?? "database",
        })).filter((hit) => !hit.href.startsWith("/custom/lead/")),
        ...(leads?.records ?? []).map((lead): Hit => ({ href: recordHref("lead", lead.id), label: lead.title, detail: "Lead", icon: "spark" })),
      ],
    };
  }, [wanted, config.leads]);

  const needle = text.trim().toLowerCase();
  const hits: Hit[] = needle
    ? [
        ...(data?.hits ?? []).filter((h, i, list) => list.findIndex((x) => x.href === h.href) === i),
        ...pages.filter((p) => p.label.toLowerCase().includes(needle)).slice(0, 4).map((p): Hit => ({ ...p, detail: "Page", icon: "chevron-right" })),
      ]
    : recent.map((r): Hit => ({ ...r, detail: "Recent", icon: "jobs" }));
  const go = (href: string) => {
    setOpen(false);
    setText("");
    input.current?.blur();
    router.push(href);
  };

  return (
    <div className="searchbox" ref={box} onBlur={(e) => !box.current?.contains(e.relatedTarget) && setOpen(false)}>
      <input
        ref={input} type="search" role="combobox" aria-expanded={open} aria-controls="search-results" aria-label="Search everything" autoComplete="off"
        placeholder="Search records and pages" value={text}
        onFocus={() => setOpen(true)}
        onChange={(e) => { setText(e.target.value); setActive(0); setOpen(true); }}
        onKeyDown={(e) => {
          if (e.key === "ArrowDown") { e.preventDefault(); setActive((i) => Math.min(i + 1, hits.length - 1)); }
          if (e.key === "ArrowUp") { e.preventDefault(); setActive((i) => Math.max(i - 1, 0)); }
          if (e.key === "Escape") { setOpen(false); input.current?.blur(); }
          if (e.key === "Enter") {
            // Not the results of a shorter word while the new ones load.
            if (hits[active] && (!needle || data?.wanted === text.trim())) go(hits[active].href);
            else if (needle) go(`/search?q=${encodeURIComponent(text.trim())}`);
          }
        }}
      />
      <kbd className="wide-only">⌘K</kbd>
      {open && (needle || hits.length) ? (
        <ul className="search-results" id="search-results" role="listbox">
          {hits.map((hit, i) => (
            <li key={hit.href} role="option" aria-selected={i === active} className={i === active ? "active" : undefined} onMouseEnter={() => setActive(i)} onMouseDown={(e) => { e.preventDefault(); go(hit.href); }}>
              <Icon name={hit.icon} size={15} /> <span>{hit.label}</span> <span className="muted small">{hit.detail}</span>
            </li>
          ))}
          {error ? <li className="muted">{error}</li> : needle && !hits.length ? <li className="muted">{loading || wanted !== text.trim() ? "Searching…" : "Nothing found"}</li> : null}
        </ul>
      ) : null}
    </div>
  );
}
