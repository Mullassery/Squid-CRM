import type { Metadata } from "next";
import "./globals.css";
import { THEME_SCRIPT } from "@/lib/theme";
import { SessionProvider } from "@/hooks/useSession";

export const metadata: Metadata = {
  title: {
    default: "Squid-CRM",
    template: "%s · Squid-CRM",
  },
  description: "Self-hosted CRM with a Rust API and a typed Next.js client.",
};

export default function RootLayout({ children }: { children: React.ReactNode }) {
  return (
    <html lang="en" suppressHydrationWarning>
      <head>
        <script dangerouslySetInnerHTML={{ __html: THEME_SCRIPT }} />
      </head>
      <body>
        <SessionProvider>{children}</SessionProvider>
      </body>
    </html>
  );
}
