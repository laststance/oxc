"use client";

import { Moon, Sun } from "lucide-react";
import { useEffect } from "react";
import { Button } from "@/components/ui/button";
import { THEME_KEY } from "./theme";

function readTheme() {
  // Private windows can block storage
  try {
    return localStorage.getItem(THEME_KEY);
  } catch {
    return null;
  }
}

/**
 * Switches between light and dark. The site header renders it.
 *
 * Without a click the site follows the operating system, also when that changes later.
 */
export function ThemeToggle() {
  useEffect(() => {
    const system = matchMedia("(prefers-color-scheme: dark)");
    const follow = () => {
      if (!readTheme()) document.documentElement.classList.toggle("dark", system.matches);
    };
    system.addEventListener("change", follow);
    return () => system.removeEventListener("change", follow);
  }, []);

  return (
    <Button
      variant="ghost"
      size="icon-lg"
      aria-label="Switch between light and dark"
      onClick={() => {
        const isDark = document.documentElement.classList.toggle("dark");
        try {
          localStorage.setItem(THEME_KEY, isDark ? "dark" : "light");
        } catch {
          // The switch still works for this page
        }
      }}
    >
      {/* CSS picks the icon, because the server does not know the theme */}
      <Moon className="dark:hidden" />
      <Sun className="hidden dark:block" />
    </Button>
  );
}
