"use client";

import Link from "next/link";
import { usePathname, useRouter } from "next/navigation";
import { useEffect, useRef, useState } from "react";
import { Icon, type IconName } from "@/components/icons";
import { Alert, Avatar, Button, IconButton, Spinner } from "@/components/ui";
import { CommandSearch } from "@/components/command-search";
import { Notifications } from "@/components/notifications";
import { RecordDialog } from "@/components/record-dialog";
import { useCrm } from "@/hooks/useCrm";
import { useSession } from "@/hooks/useSession";
import { objectInfo } from "@/lib/crm";
import { applyTheme, storedTheme, type Theme } from "@/lib/theme";

interface NavItem {
  href: string;
  label: string;
  icon: IconName;
}

const read = (key: string): string[] => {
  try {
    return JSON.parse(window.localStorage.getItem(key) ?? "[]") as string[];
  } catch {
    return [];
  }
};

/** Open state of a menu that closes on Escape and on a click elsewhere. */
export function useMenu() {
  const [open, setOpen] = useState(false);
  const box = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!open) return;
    const away = (e: MouseEvent) => !box.current?.contains(e.target as Node) && setOpen(false);
    const escape = (e: KeyboardEvent) => e.key === "Escape" && setOpen(false);
    document.addEventListener("mousedown", away);
    document.addEventListener("keydown", escape);
    return () => {
      document.removeEventListener("mousedown", away);
      document.removeEventListener("keydown", escape);
    };
  }, [open]);
  return { open, setOpen, box };
}

export function AppShell({ children }: { children: React.ReactNode }) {
  const pathname = usePathname();
  const { session, signOut } = useSession();
  const { config, customObjects, favorites, recent } = useCrm();
  const [folded, setFolded] = useState<string[]>([]);
  const [narrow, setNarrow] = useState(false);
  const [drawer, setDrawer] = useState(false);
  const [creating, setCreating] = useState<string | null>(null);
  const [theme, setTheme] = useState<Theme>("system");
  const { open: createOpen, setOpen: setCreateOpen, box: createBox } = useMenu();
  const { open: accountOpen, setOpen: setAccountOpen, box: accountBox } = useMenu();

  useEffect(() => {
    setFolded(read("nav-folded"));
    setNarrow(window.localStorage.getItem("nav-narrow") === "1");
    setTheme(storedTheme());
    const media = window.matchMedia("(prefers-color-scheme: dark)");
    const follow = () => storedTheme() === "system" && applyTheme("system");
    media.addEventListener("change", follow);
    return () => media.removeEventListener("change", follow);
  }, []);
  useEffect(() => setDrawer(false), [pathname]);
  useEffect(() => {
    if (!drawer) return;
    const escape = (e: KeyboardEvent) => e.key === "Escape" && setDrawer(false);
    document.addEventListener("keydown", escape);
    return () => document.removeEventListener("keydown", escape);
  }, [drawer]);

  if (!session) {
    return (
      <div className="loading-block" style={{ minHeight: "100vh", justifyContent: "center" }}>
        <Spinner large />
      </div>
    );
  }

  const groups: { name: string; items: NavItem[] }[] = [
    {
      name: "CRM",
      items: [
        { href: "/objects/people", label: "People", icon: "users" },
        { href: "/objects/companies", label: "Companies", icon: "building" },
        { href: "/objects/opportunities", label: "Opportunities", icon: "target" },
        ...customObjects.map((o) => ({ href: `/custom/${o.nameSingular}`, label: o.labelPlural, icon: "database" as const })),
      ],
    },
    {
      name: "Sales",
      items: [
        ...(config.leads ? [{ href: "/objects/leads", label: "Leads", icon: "spark" as const }] : []),
        { href: "/pipelines", label: "Pipelines", icon: "board" },
        { href: "/forecast", label: "Forecast", icon: "forecast" },
      ],
    },
    {
      name: "Engagement",
      items: [
        { href: "/activities", label: "Activities", icon: "pulse" },
        { href: "/tasks", label: "Tasks", icon: "check" },
        { href: "/calendar", label: "Calendar", icon: "calendar" },
        { href: "/communications", label: "Emails & messages", icon: "mail" },
        { href: "/objects/notes", label: "Notes", icon: "note" },
      ],
    },
    {
      name: "Data & insights",
      items: [
        { href: "/audiences", label: "Audiences", icon: "filter" },
        { href: "/reports", label: "Reports", icon: "chart" },
        { href: "/data-quality", label: "Data quality", icon: "shield" },
        { href: "/files", label: "Files", icon: "file" },
      ],
    },
    {
      name: "Administration",
      items: [
        { href: "/settings/members", label: "Members & roles", icon: "users" },
        { href: "/settings/webhooks", label: "Webhooks & API", icon: "webhook" },
        { href: "/settings/pipelines", label: "Pipeline setup", icon: "board" },
        { href: "/settings/metadata", label: "Data model", icon: "database" },
        { href: "/settings", label: "Settings", icon: "settings" },
      ],
    },
  ];
  const flat = groups.flatMap((g) => g.items);
  // The most specific address wins: /settings is also the start of its pages.
  const active = flat.filter((i) => pathname === i.href || pathname.startsWith(`${i.href}/`)).sort((a, b) => b.href.length - a.href.length)[0]?.href;
  const link = (item: NavItem) => (
    <Link key={item.href} href={item.href} title={narrow ? item.label : undefined} aria-current={active === item.href ? "page" : undefined} className={`nav-link${active === item.href ? " active" : ""}`}>
      <span className="nav-icon"><Icon name={item.icon} size={17} /></span>
      <span className="nav-text">{item.label}</span>
    </Link>
  );
  const fold = (name: string) => {
    const next = folded.includes(name) ? folded.filter((f) => f !== name) : [...folded, name];
    setFolded(next);
    window.localStorage.setItem("nav-folded", JSON.stringify(next));
  };
  const shortcuts = (title: string, items: { href: string; label: string }[], icon: IconName) =>
    items.length ? (
      <NavGroup name={title} folded={folded.includes(title)} onFold={fold}>{items.map((i) => link({ ...i, icon }))}</NavGroup>
    ) : null;

  return (
    <div className={`app-shell${narrow ? " narrow" : ""}${drawer ? " drawer-open" : ""}`}>
      <a className="skip-link" href="#content">Skip to content</a>
      <aside className="sidebar" id="navigation">
        <Link className="brand" href="/dashboard">
          <span className="brand-mark">S</span>
          <div className="nav-text">
            <div className="brand-name">Squid-CRM</div>
            <div className="brand-workspace">{session.workspace.displayName}</div>
          </div>
        </Link>
        <nav aria-label="Main">
          <div className="nav-section">{link({ href: "/dashboard", label: "Home", icon: "home" })}</div>
          {shortcuts("Favourites", favorites, "star")}
          {groups.map((g) => <NavGroup key={g.name} name={g.name} folded={folded.includes(g.name)} onFold={fold}>{g.items.map(link)}</NavGroup>)}
          {shortcuts("Recently visited", recent.slice(0, 5), "jobs")}
        </nav>
        <button type="button" className="nav-link nav-collapse" aria-pressed={narrow} onClick={() => {
          setNarrow(!narrow);
          window.localStorage.setItem("nav-narrow", narrow ? "0" : "1");
        }}>
          <span className="nav-icon"><Icon name={narrow ? "chevron-right" : "chevron-left"} size={17} /></span>
          <span className="nav-text">Collapse</span>
        </button>
      </aside>
      <div className="nav-backdrop" role="presentation" onClick={() => setDrawer(false)} />

      <div className="main">
        <header className="topbar">
          <IconButton icon="menu" label="Open navigation" className="menu-button" aria-expanded={drawer} aria-controls="navigation" onClick={() => setDrawer(true)} />
          <CommandSearch pages={[{ href: "/dashboard", label: "Home" }, ...flat]} />
          <div className="header-actions">
            {config.can.update ? (
              <div className="menu" ref={createBox}>
                <Button size="sm" variant="primary" aria-haspopup="menu" aria-expanded={createOpen} aria-label="Create" onClick={() => setCreateOpen(!createOpen)}><Icon name="plus" size={15} /> <span className="wide-only">Create</span></Button>
                {createOpen ? (
                  <div className="menu-list" role="menu">
                    {[...(config.leads ? ["lead"] : []), "person", "company", "opportunity", "task", "note"].map((object) => {
                      const info = objectInfo(object);
                      return info ? <button key={object} type="button" role="menuitem" onClick={() => { setCreateOpen(false); setCreating(object); }}><Icon name={info.icon} size={15} /> {info.label}</button> : null;
                    })}
                  </div>
                ) : null}
              </div>
            ) : null}
            <Notifications />
            <div className="menu" ref={accountBox}>
              <button type="button" className="avatar-button" aria-haspopup="menu" aria-expanded={accountOpen} aria-label="Account" onClick={() => setAccountOpen(!accountOpen)}><Avatar name={session.user.email} size="sm" /></button>
              {accountOpen ? (
                <div className="menu-list" role="menu">
                  <div className="menu-note"><strong>{session.user.email}</strong><span>{session.workspace.displayName} · {session.role.toLowerCase()}</span></div>
                  <Link role="menuitem" href="/settings/profile" onClick={() => setAccountOpen(false)}><Icon name="users" size={15} /> Profile</Link>
                  <div className="menu-note"><label htmlFor="theme">Theme</label>
                    <select id="theme" className="select" value={theme} onChange={(e) => { const next = e.target.value as Theme; setTheme(next); applyTheme(next); }}>
                      <option value="system">Match system</option><option value="light">Light</option><option value="dark">Dark</option>
                    </select></div>
                  <button type="button" role="menuitem" onClick={() => void signOut()}><Icon name="logout" size={15} /> Sign out</button>
                </div>
              ) : null}
            </div>
          </div>
        </header>
        <main className="content" id="content">{children}</main>
      </div>
      {creating ? <RecordDialog object={creating} open onClose={() => setCreating(null)} /> : null}
    </div>
  );
}

function NavGroup({ name, folded, onFold, children }: { name: string; folded: boolean; onFold: (name: string) => void; children: React.ReactNode }) {
  return (
    <div className="nav-section">
      <button type="button" className="nav-label" aria-expanded={!folded} onClick={() => onFold(name)}>{name} <Icon name={folded ? "chevron-right" : "chevron-down"} size={12} /></button>
      {folded ? null : children}
    </div>
  );
}

export function AppGate({ children }: { children: React.ReactNode }) {
  const { session, loading, error, refresh } = useSession();
  const router = useRouter();

  useEffect(() => {
    if (!loading && !session && !error) {
      router.replace("/signin");
    }
  }, [loading, session, error, router]);

  if (loading) {
    return (
      <div className="loading-block" style={{ minHeight: "100vh", justifyContent: "center" }}>
        <Spinner large />
      </div>
    );
  }

  if (!session) {
    return error ? (
      <div className="loading-block" style={{ minHeight: "100vh", justifyContent: "center" }}>
        <Alert tone="error">{error}</Alert>
        <Button onClick={() => void refresh()}>Try again</Button>
      </div>
    ) : null;
  }

  return <>{children}</>;
}