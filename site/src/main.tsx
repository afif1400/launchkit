import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { SiteProviders } from "@/components/site/SiteProviders";
import { HomePage } from "@/pages/HomePage";
import "@/styles/globals.css";

const root = document.getElementById("root");
if (root) {
  createRoot(root).render(
    <StrictMode>
      <SiteProviders>
        <HomePage />
      </SiteProviders>
    </StrictMode>,
  );
}
