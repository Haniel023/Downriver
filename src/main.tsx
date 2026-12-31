import React from "react";
import ReactDOM from "react-dom/client";
import { getCurrentWindow } from "@tauri-apps/api/window";
import App from "./App";
import { ItemWindow } from "./ItemWindow";

// The app names its windows "main" and "item-<id>".
const item = /^item-(\d+)$/.exec(getCurrentWindow().label);

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    {item ? <ItemWindow id={Number(item[1])} /> : <App />}
  </React.StrictMode>,
);
