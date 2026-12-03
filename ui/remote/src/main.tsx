import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { ApiProvider } from "@om/shared";
import { createHttpApiClient } from "./api/http";
import { App } from "./App";

createRoot(document.getElementById("root") as HTMLElement).render(
  <StrictMode>
    <ApiProvider client={createHttpApiClient()}>
      <App />
    </ApiProvider>
  </StrictMode>,
);
