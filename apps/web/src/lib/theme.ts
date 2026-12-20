export type Theme = "light" | "dark" | "system";

/** Runs before the first paint, so the page never flashes the other theme. */
export const THEME_SCRIPT = `(function(){var t;try{t=localStorage.getItem("theme")}catch(e){}
if(t!=="light"&&t!=="dark")t=matchMedia("(prefers-color-scheme: dark)").matches?"dark":"light";
document.documentElement.dataset.theme=t})()`;

export function storedTheme(): Theme {
  const value = typeof window === "undefined" ? null : window.localStorage.getItem("theme");
  return value === "light" || value === "dark" ? value : "system";
}

export function applyTheme(theme: Theme) {
  window.localStorage.setItem("theme", theme);
  const dark = theme === "dark" || (theme === "system" && window.matchMedia("(prefers-color-scheme: dark)").matches);
  document.documentElement.dataset.theme = dark ? "dark" : "light";
}
