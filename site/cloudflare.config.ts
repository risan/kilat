import { defineConfig } from "cf/config";

export default defineConfig({
  worker: {
    name: "kilat-site",
    compatibilityDate: "2026-12-20",
    workersDev: false,
    domains: ["kilat.risanb.com"],
    assets: { notFoundHandling: "404-page" },
  },
});
