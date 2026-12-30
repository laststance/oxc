"use client";

import { useEffect } from "react";

/** Focuses the search box of the page when someone presses `/`. The root layout renders it once. */
export function SearchShortcut() {
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "/" || event.metaKey || event.ctrlKey || event.altKey) return;
      // Inside a text field, `/` is a character
      if (
        event.target instanceof HTMLElement
        && event.target.matches("input, textarea, select, [contenteditable]")
      ) {
        return;
      }
      const box = document.querySelector<HTMLInputElement>("[data-search-input]");
      if (!box) return;
      event.preventDefault();
      box.focus();
      box.select();
    };
    document.addEventListener("keydown", onKeyDown);
    return () => document.removeEventListener("keydown", onKeyDown);
  }, []);
  return null;
}
