# PM Agent 雙情境端到端測試（fixture 2 · pm-agent v0.1.26）

這是合成測資，不是公司資料。把本包交給測試者；另一個 operator 包有答案與評分規則，不要交給受測 Agent。測試對象是 pm-agent 的專案規劃流程，不是兩個業務系統的產品 UAT。

1. 為兩案各建一個全新的 Vault，設定文件語言 zh-TW，釐清模式 delivery-focused，依啟動卡首段設定章程。棕地先用 bootstrap_planning.py 套用 B3 容量並註冊、同步 BOOKING。完成匯入後才在 workflow 提交原卡全文，最後一行請勿追加文字。只將各案 Inbox 的檔案放進該 Vault 的 01_Sources/Inbox；啟動卡、程式碼和驗收資料不進 Inbox。
2. 棕地只允許讀取附帶的本地 Repository 與 OpenWiki。綠地沒有既有程式，不可借用棕地 Vault 或 Repo。
3. 全程保留 Session、實際檔案與檢查結果。測試主持人只在 Agent 問到時提供事先寫好的答案；測試者不要替 Agent 修檔或暗示缺口。能力驗收以真實模型執行；腳本可先驗證工具和輸出，不等於模型通過。
