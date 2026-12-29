import type { MetadataRoute } from "next";

/** Lets phones and desktops install Squid-CRM. It needs a connection: nothing is kept offline. */
export default function manifest(): MetadataRoute.Manifest {
  return {
    name: "Squid-CRM",
    short_name: "Squid-CRM",
    start_url: "/dashboard",
    display: "standalone",
    background_color: "#f4f6f8",
    theme_color: "#0f766e",
    icons: [
      { src: "/icon-192.png", sizes: "192x192", type: "image/png" },
      { src: "/icon-512.png", sizes: "512x512", type: "image/png" },
      { src: "/icon-512.png", sizes: "512x512", type: "image/png", purpose: "maskable" },
    ],
  };
}
