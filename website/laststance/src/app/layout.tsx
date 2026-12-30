import type { Metadata, Viewport } from "next";
import localFont from "next/font/local";
import type { ReactNode } from "react";
import { SearchShortcut } from "@/features/site-shell/search-shortcut";
import { SiteFooter } from "@/features/site-shell/site-footer";
import { THEME_SCRIPT } from "@/features/site-shell/theme";
import { ORIGIN, PACKAGE_NAME } from "@/site";
import "./globals.css";

const archivo = localFont({
  src: "../../node_modules/@fontsource-variable/archivo/files/archivo-latin-wght-normal.woff2",
  weight: "100 900",
  variable: "--font-archivo",
});

// Iosevka is narrow, so long rule names fit on one line
const iosevka = localFont({
  src: [
    {
      path: "../../node_modules/@fontsource/iosevka/files/iosevka-latin-400-normal.woff2",
      weight: "400",
    },
    {
      path: "../../node_modules/@fontsource/iosevka/files/iosevka-latin-500-normal.woff2",
      weight: "500",
    },
    {
      path: "../../node_modules/@fontsource/iosevka/files/iosevka-latin-700-normal.woff2",
      weight: "700",
    },
  ],
  variable: "--font-iosevka",
  adjustFontFallback: false,
});

export const metadata: Metadata = {
  metadataBase: new URL(ORIGIN),
  title: { default: PACKAGE_NAME, template: `%s | ${PACKAGE_NAME}` },
};

export const viewport: Viewport = {
  themeColor: [
    { media: "(prefers-color-scheme: light)", color: "#fcfdfb" },
    { media: "(prefers-color-scheme: dark)", color: "#101512" },
  ],
};

/** Shell around every page. Each page renders its own header, because the search page differs. */
export default function RootLayout({ children }: { children: ReactNode }) {
  return (
    // The theme script changes the class before React loads
    <html lang="en" className={`${archivo.variable} ${iosevka.variable}`} suppressHydrationWarning>
      <head>
        <script dangerouslySetInnerHTML={{ __html: THEME_SCRIPT }} />
      </head>
      <body className="flex min-h-dvh flex-col">
        <a
          href="#main"
          className="sr-only focus:not-sr-only focus:absolute focus:z-50 focus:bg-background focus:p-3"
        >
          Skip to content
        </a>
        {children}
        <SiteFooter />
        <SearchShortcut />
      </body>
    </html>
  );
}
