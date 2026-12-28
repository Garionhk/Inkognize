const EN = {
  covers: "Covers", language: "Language", theme: "Appearance", auto: "Like this device", light: "Light", dark: "Dark", close: "Close",
  comfy_on: "ComfyUI is ready", comfy_off: "ComfyUI does not answer. Start it, then", try_again: "Try again", checking: "Looking for ComfyUI…",
  what: "What to paint", ideas: "One idea per line. Each line becomes a cover.", ideas_hint: "White cranes over gold clouds\nA rainy street with paper lanterns", style: "Style",
  s_none: "As described", s_gouache: "Gouache", s_woodblock: "Woodblock", s_paper: "Paper cut", s_lino: "Linocut", s_riso: "Risograph", s_ink: "Ink wash", s_porcelain: "Porcelain", s_poster: "Old poster", s_modern: "Mid-century", s_botanical: "Botanical",
  count: "Of each idea", calm: "Leave a quiet space for the title", with_banner: "Also paint a matching banner",
  how: "How ComfyUI paints", by_model: "Choose a model", by_workflow: "My own workflow", model: "Model", few: "{n} steps", more: "More settings",
  clip: "Text encoder", kind: "Its type", vae: "VAE", lora: "LoRA", no_lora: "None", strength: "LoRA strength", steps: "Steps", cfg: "Guidance", sampler: "Sampler", scheduler: "Scheduler",
  cover_size: "Cover size", banner_size: "Banner size", width: "Width", height: "Height", seed: "Seed", seed_hint: "Random", ending: "Added to every picture", calm_words: "Added for the quiet space", banner_words: "Added to every banner", reset: "Back to the usual settings",
  workflow: "Workflow", add_workflow: "Add a workflow file", remove: "Remove", no_workflows: "None added yet",
  workflow_help: "In ComfyUI, open your workflow and choose Export (API). The description goes into the text box joined to the sampler's “positive” input, or wherever the file says %prompt%.",
  workflow_added: "Added. The size and the seed are set by this page.", workflow_size: "Added. It has no size that can be set here, so it keeps its own. Write %width% and %height% where they belong to change that.",
  programs: "ComfyUI and Ollama", comfy_url: "Address of ComfyUI", ollama_url: "Address of Ollama", wait: "Wait while Ollama is working", free: "Free the graphics card afterwards", save: "Save", saved: "Saved",
  paint: "Paint", total_1: "1 cover", total: "{n} covers", ordered: "Added to the queue",
  queue: "Being painted", waiting: "Waiting", ollama: "Waiting for Ollama to finish", painting_cover: "Painting the cover", painting_banner: "Painting the banner", stop: "Stop", dismiss: "Dismiss", retry: "Try again",
  your_covers: "Your covers", none: "No covers yet", none_sub: "Describe one or more on the left, then press Paint.", folder: "Kept in {folder}",
  title_here: "Your title", no_banner: "No banner", download: "Download", use_again: "Use these settings", again: "Paint another", again_banner: "New banner", del: "Delete", del_sure: "Delete this cover and its banner? This can't be undone.", del_yes: "Delete", keep: "Keep", deleted: "Deleted",
  use_in: "In Inkognize, open Cover and title, press “Use my own picture” and choose both files.", made_with: "Painted with", used_seed: "Seed", description: "Description",
  e_offline: "Inkognize Covers is not running.", e_internal: "Something went wrong.", e_comfy: "ComfyUI does not answer.", e_comfy_failed: "ComfyUI could not paint this.", e_comfy_models: "No suitable model was found.",
  e_no_idea: "Describe what to paint.", e_size: "Sizes go from 256 to 2048.", e_no_workflow: "This workflow is not there any more.", e_no_model: "Choose a model.", e_too_many: "Too many are waiting. Try again later.", e_bad_address: "An address starts with http://", e_disk: "The files could not be written. Is the disk full?", e_not_found: "This cover is not there any more.",
  e_workflow_format: "This is not an API workflow. In ComfyUI, choose Export (API).", e_workflow_text: "No text box leads to the sampler. Write %prompt% where the description belongs, then export again.", e_workflow_name: "Give the file a simple name, with letters and numbers.",
};
const ZH = {
  covers: "封面", language: "語言", theme: "外觀", auto: "跟隨裝置", light: "淺色", dark: "深色", close: "關閉",
  comfy_on: "ComfyUI 已就緒", comfy_off: "ComfyUI 沒有回應，請先啟動，然後", try_again: "再試一次", checking: "正在尋找 ComfyUI…",
  what: "繪製內容", ideas: "每行一個構想，每行會成為一個封面。", ideas_hint: "金色雲上的白鶴\n掛著紙燈籠的雨中街道", style: "風格",
  s_none: "依描述", s_gouache: "水粉", s_woodblock: "木版畫", s_paper: "剪紙", s_lino: "膠版畫", s_riso: "孔版印刷", s_ink: "水墨", s_porcelain: "青花瓷", s_poster: "舊海報", s_modern: "中世紀現代", s_botanical: "植物圖鑑",
  count: "每個構想的數量", calm: "為標題留出空白", with_banner: "同時繪製相配的橫幅",
  how: "ComfyUI 如何繪製", by_model: "選擇模型", by_workflow: "我的工作流程", model: "模型", few: "{n} 步", more: "更多設定",
  clip: "文字編碼器", kind: "編碼器類型", vae: "VAE", lora: "LoRA", no_lora: "無", strength: "LoRA 強度", steps: "步數", cfg: "引導強度", sampler: "取樣器", scheduler: "排程器",
  cover_size: "封面尺寸", banner_size: "橫幅尺寸", width: "寬", height: "高", seed: "種子", seed_hint: "隨機", ending: "加到每張圖片", calm_words: "為留白加上", banner_words: "加到每張橫幅", reset: "恢復一般設定",
  workflow: "工作流程", add_workflow: "加入工作流程檔案", remove: "移除", no_workflows: "尚未加入",
  workflow_help: "在 ComfyUI 開啟工作流程，選擇 Export (API)。描述會放入連接取樣器「positive」的文字框，或檔案中寫有 %prompt% 的位置。",
  workflow_added: "已加入。尺寸和種子由此頁設定。", workflow_size: "已加入。此流程沒有可設定的尺寸，會使用自己的尺寸。如要更改，請在相應位置寫上 %width% 和 %height%。",
  programs: "ComfyUI 與 Ollama", comfy_url: "ComfyUI 位址", ollama_url: "Ollama 位址", wait: "Ollama 工作時等候", free: "完成後釋放顯示卡", save: "儲存", saved: "已儲存",
  paint: "繪製", total_1: "1 個封面", total: "{n} 個封面", ordered: "已加入佇列",
  queue: "正在繪製", waiting: "等候中", ollama: "正在等 Ollama 完成", painting_cover: "正在繪製封面", painting_banner: "正在繪製橫幅", stop: "停止", dismiss: "關閉", retry: "再試一次",
  your_covers: "你的封面", none: "還沒有封面", none_sub: "描述一個或多個封面，然後按「繪製」。", folder: "儲存在 {folder}",
  title_here: "你的標題", no_banner: "沒有橫幅", download: "下載", use_again: "使用這些設定", again: "再繪一個", again_banner: "新橫幅", del: "刪除", del_sure: "刪除此封面和橫幅？此操作無法復原。", del_yes: "刪除", keep: "保留", deleted: "已刪除",
  use_in: "在墨識開啟「封面與名稱」，按「使用自己的圖片」，然後選擇兩個檔案。", made_with: "繪製工具", used_seed: "種子", description: "描述",
  e_offline: "墨識封面沒有執行。", e_internal: "發生錯誤。", e_comfy: "ComfyUI 沒有回應。", e_comfy_failed: "ComfyUI 無法繪製。", e_comfy_models: "找不到合適的模型。",
  e_no_idea: "請描述要繪製的內容。", e_size: "尺寸須為 256 至 2048。", e_no_workflow: "此工作流程已不存在。", e_no_model: "請選擇模型。", e_too_many: "等候的太多，請稍後再試。", e_bad_address: "位址須以 http:// 開頭", e_disk: "無法寫入檔案，磁碟是否已滿？", e_not_found: "此封面已不存在。",
  e_workflow_format: "這不是 API 工作流程。請在 ComfyUI 選擇 Export (API)。", e_workflow_text: "找不到連接取樣器的文字框。請在描述的位置寫上 %prompt%，再匯出一次。", e_workflow_name: "請用簡單的檔案名稱，只含文字和數字。",
};
let lang = localStorage.getItem("lang") || (navigator.language.startsWith("zh") ? "zh-Hant" : "en");
document.documentElement.lang = lang;
export const language = () => lang;
export function setLanguage(next) {
  lang = next;
  localStorage.setItem("lang", next);
  document.documentElement.lang = next;
}
export const t = (key, values = {}) => ((lang === "en" ? EN : ZH)[key] ?? EN[key] ?? key).replace(/\{(\w+)\}/g, (_, name) => values[name] ?? "");
