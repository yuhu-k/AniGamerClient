const btn = document.getElementById("syncBtn");
const statusEl = document.getElementById("status");

btn.addEventListener("click", () => {
  statusEl.textContent = "同步中...";
  statusEl.style.color = "#fbbf24";
  chrome.runtime.sendMessage({ type: "MANUAL_SYNC" }, (res) => {
    if (chrome.runtime.lastError) {
      statusEl.textContent = "擴充功能錯誤：" + chrome.runtime.lastError.message;
      statusEl.style.color = "#f87171";
      return;
    }
    if (res && res.ok) {
      statusEl.textContent = "✅ 已成功同步至播放器！";
      statusEl.style.color = "#34d399";
    } else {
      statusEl.textContent = "❌ " + (res?.error || "同步失敗");
      statusEl.style.color = "#f87171";
    }
  });
});
