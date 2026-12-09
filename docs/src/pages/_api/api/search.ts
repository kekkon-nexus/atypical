import { createFromSource, type SearchAPI } from "fumadocs-core/search/server";

import { source } from "@/lib/source";

export const { GET }: Pick<SearchAPI, "GET"> = createFromSource(source);
