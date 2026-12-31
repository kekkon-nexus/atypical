import * as icons from "@remixicon/react";
import { defineDocs } from "fumadocs-mdx/macro";
import { createPress, type HeadTag } from "fumapress";
import { metaSchema, pageSchema } from "fumapress/schema";
import { createElement } from "react";

import { SearchDialog } from "@/components/search";
import { searchTrigger } from "@/components/search-trigger";
import { ThemeSwitch } from "@/components/theme-switch";
import { appName, gitConfig } from "@/lib/shared";

const docs = defineDocs({
  dir: "content/docs",
  docs: {
    schema: pageSchema,
    postprocess: {
      includeProcessedMarkdown: true,
    },
  },
  meta: {
    schema: metaSchema,
  },
});

export const app = createPress(
  { docs: docs.toFumadocsSource() },
  {
    baseSlugs: ["docs"],
    icon(icon) {
      if (!icon || !(icon in icons)) {
        return;
      }

      // oxlint-disable-next-line import/namespace
      return createElement(icons[icon as keyof typeof icons]);
    },
  },
);

export default app.config({
  site: {
    name: appName,
    baseUrl: "https://atypical.kekkon.nexus",
    git: {
      ...gitConfig,
      rootDir: "..",
    },
  },
  head({ page }): HeadTag[] {
    if (!page) {
      return [
        { tag: "link", attrs: { rel: "icon", href: "/favicon.ico", sizes: "32x32" } },
        { tag: "link", attrs: { rel: "icon", href: "/favicon.svg", type: "image/svg+xml" } },
      ];
    }

    return [{ tag: "title", children: `${page.data.title} | ${appName}` }];
  },
  ui: {
    layoutProps: {
      nav: {
        title: (
          <span className="rounded-md bg-primary-foreground px-1.5 py-0.5 font-medium text-primary">
            {appName}
          </span>
        ),
      },
      slots: { searchTrigger, themeSwitch: ThemeSwitch },
      links: [{ text: "Documentation", url: "/docs", active: "nested-url" }],
    },
    providerProps: {
      search: {
        SearchDialog,
      },
    },
  },
});
