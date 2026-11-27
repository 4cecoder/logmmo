import type { NextConfig } from "next";

const nextConfig: NextConfig = {
  output: "export",
  basePath: "/logmmo",
  assetPrefix: "/logmmo/",
  images: { unoptimized: true },
  trailingSlash: true,
};

export default nextConfig;
