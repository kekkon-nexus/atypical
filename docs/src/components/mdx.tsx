import defaultMdxComponents from "fumadocs-ui/mdx";
import type { MDXComponents } from "mdx/types";

import { BenchTable } from "@/components/bench-table";

export function getMDXComponents(components?: MDXComponents) {
  return {
    ...defaultMdxComponents,
    BenchTable,
    ...components,
  } satisfies MDXComponents;
}

export const useMDXComponents = getMDXComponents;

export default getMDXComponents();

declare global {
  type MDXProvidedComponents = ReturnType<typeof getMDXComponents>;
}
