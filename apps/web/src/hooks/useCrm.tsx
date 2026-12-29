"use client";

import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState } from "react";
import { crm, type CrmConfig, type CrmField } from "@/lib/crm";
import { formatApiError } from "@/lib/api";
import { gql, queries } from "@/lib/graphql";
import type { ObjectMetadata } from "@/lib/types";
import { useAsyncData } from "./useAsyncData";
import { Icon } from "@/components/icons";
import { LoadingBlock } from "@/components/ui";

export interface Shortcut {
  href: string;
  label: string;
}

interface Toast {
  id: number;
  tone: "success" | "error";
  text: string;
}

interface CrmContextValue {
  config: CrmConfig;
  customObjects: ObjectMetadata[];
  favorites: Shortcut[];
  recent: Shortcut[];
  toggleFavorite: (item: Shortcut) => void;
  visited: (item: Shortcut) => void;
  forget: (href: string) => void;
  notify: (text: string, tone?: Toast["tone"]) => void;
  /** Run something that can fail and tell the user if it does. */
  attempt: <T>(action: () => Promise<T>, done?: string) => Promise<T | undefined>;
  /** Changes whenever a record is created through a dialog. */
  version: number;
  changed: () => void;
}

const CrmContext = createContext<CrmContextValue | null>(null);
const NOTHING: CrmConfig = {
  leads: false,
  memberId: null,
  can: { read: false, update: false, archive: false, destroy: false, shareViews: false, configure: false, automate: false, connect: false },
};

export function CrmProvider({ children }: { children: React.ReactNode }) {
  const { data: config, error } = useAsyncData(() => crm.config(), []);
  const { data: objects } = useAsyncData(
    () => gql<{ objects: { edges: { node: ObjectMetadata }[] } }>(queries.objects, { first: 100 }),
    [],
  );
  const [favorites, setFavorites] = useState<Shortcut[]>([]);
  const [recent, setRecent] = useState<Shortcut[]>([]);
  const [toasts, setToasts] = useState<Toast[]>([]);
  const [version, setVersion] = useState(0);
  const loaded = useRef(false);

  useEffect(() => {
    let active = true;
    Promise.all([crm.preference<Shortcut[]>("favorites"), crm.preference<Shortcut[]>("recent")])
      .then(([f, r]) => {
        if (!active) return;
        setFavorites(Array.isArray(f) ? f : []);
        // Pages opened before this arrived stay on top.
        setRecent((now) => merge(now, Array.isArray(r) ? r : []));
        loaded.current = true;
      })
      .catch(() => undefined);
    return () => {
      active = false;
    };
  }, []);

  const notify = useCallback((text: string, tone: Toast["tone"] = "success") => {
    const id = Date.now() + Math.random();
    setToasts((all) => [...all.slice(-3), { id, tone, text }]);
    setTimeout(() => setToasts((all) => all.filter((t) => t.id !== id)), tone === "error" ? 8000 : 4000);
  }, []);

  const attempt = useCallback(
    async <T,>(action: () => Promise<T>, done?: string) => {
      try {
        const result = await action();
        if (done) notify(done);
        return result;
      } catch (cause) {
        notify(formatApiError(cause), "error");
        return undefined;
      }
    },
    [notify],
  );

  // Saved whenever they change, once the stored ones are known.
  useEffect(() => {
    if (!loaded.current) return;
    const timer = setTimeout(() => void crm.setPreference("recent", recent).catch(() => undefined), 800);
    return () => clearTimeout(timer);
  }, [recent]);

  const value = useMemo<CrmContextValue>(
    () => ({
      config: config ?? NOTHING,
      customObjects: (objects?.objects.edges ?? []).map((e) => e.node).filter((o) => !o.isSystem),
      favorites,
      recent,
      toggleFavorite: (item) => {
        const next = favorites.some((f) => f.href === item.href)
          ? favorites.filter((f) => f.href !== item.href)
          : [...favorites, item].slice(-30);
        setFavorites(next);
        void attempt(() => crm.setPreference("favorites", next));
      },
      visited: (item) => setRecent((now) => (now[0]?.href === item.href && now[0].label === item.label ? now : merge([item], now))),
      forget: (href) => setRecent((now) => now.filter((r) => r.href !== href)),
      notify,
      attempt,
      version,
      changed: () => setVersion((v) => v + 1),
    }),
    [config, objects, favorites, recent, notify, attempt, version],
  );

  return (
    <CrmContext.Provider value={value}>
      {error ? <div className="alert error" role="alert">{error}</div> : null}
      {/* Drawn once it is known what the member may do, so nothing appears late or is saved without it. */}
      {config || error ? children : <LoadingBlock label="Loading workspace…" />}
      <div className="toasts" role="status" aria-live="polite">
        {toasts.map((toast) => (
          <div key={toast.id} className={`toast ${toast.tone}`}>
            <Icon name={toast.tone === "error" ? "alert" : "check"} size={16} />
            <span>{toast.text}</span>
            <button type="button" className="icon-btn" aria-label="Dismiss message" onClick={() => setToasts((all) => all.filter((t) => t.id !== toast.id))}>
              <Icon name="close" size={14} />
            </button>
          </div>
        ))}
      </div>
    </CrmContext.Provider>
  );
}

function merge(first: Shortcut[], rest: Shortcut[]): Shortcut[] {
  return [...first, ...rest.filter((r) => !first.some((f) => f.href === r.href))].slice(0, 8);
}

export function useCrm(): CrmContextValue {
  const context = useContext(CrmContext);
  if (!context) throw new Error("useCrm must be used within CrmProvider");
  return context;
}

/** The field catalogue of an object. */
export function useFields(object: string) {
  return useAsyncData<CrmField[]>(() => crm.fields(object), [object]);
}
