"use client";

import type { ReactNode } from "react";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";

/**
 * Shows one command per package manager.
 *
 * The install guide renders it. The first tab is in the static HTML, so the page works without
 * JavaScript too.
 *
 * @param commands - Name of the package manager and its rendered command.
 */
export function PackageManagerTabs({
  commands,
}: {
  commands: { name: string; block: ReactNode }[];
}) {
  return (
    <Tabs defaultValue={commands[0]?.name}>
      <TabsList aria-label="Package manager">
        {commands.map(({ name }) => (
          <TabsTrigger key={name} value={name}>
            {name}
          </TabsTrigger>
        ))}
      </TabsList>
      {commands.map(({ name, block }) => (
        <TabsContent key={name} value={name}>
          {block}
        </TabsContent>
      ))}
    </Tabs>
  );
}
