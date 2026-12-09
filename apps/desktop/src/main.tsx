import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import { PreferencesProvider } from "./lib/preferences";
import Overlay from "./overlay/Overlay";
import { isOverlayRoute } from "./overlay/preview";
import "@fontsource-variable/nunito";
import "./index.css";

// The dictation preview window loads the same bundle on `#/overlay`.
const overlay = isOverlayRoute(window.location.hash);

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    {overlay ? (
      <PreferencesProvider>
        <Overlay />
      </PreferencesProvider>
    ) : (
      <App />
    )}
  </React.StrictMode>,
);
