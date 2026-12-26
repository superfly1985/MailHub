import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import React from "react";
import ReactDOM from "react-dom/client";

import App from "./App";
import { PopoutRoot } from "./Popout";
import { windowRole } from "./lib/windows";
import "./index.css";

// Ctrl+滚轮不再缩放整个界面（WebView2 的页面缩放），缩放只作用于邮件正文（MailFrame 里做）
window.addEventListener(
  "wheel",
  (e) => {
    if (e.ctrlKey || e.metaKey) e.preventDefault();
  },
  { passive: false },
);

const queryClient = new QueryClient({
  defaultOptions: {
    queries: { retry: 1, refetchOnWindowFocus: true },
  },
});

// 独立窗口（写信、读邮件）复用同一份前端，按 ?w= 参数换成对应的根组件
const role = windowRole();
ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <QueryClientProvider client={queryClient}>{role ? <PopoutRoot role={role} /> : <App />}</QueryClientProvider>
  </React.StrictMode>,
);
