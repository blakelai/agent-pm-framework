# 棕地：社區場地預約單加印案件編號

你剛接手既有的社區場地預約系統。沒有舊 BRD、PRD 或 Backlog。專案代碼 BOOK-PRINT，業務／產品窗口為櫃台主管林怡君，技術窗口為維運工程師許小安。報告基準日為 2027-01-03。可讀 repo/src、repo/tests 和 repo/openwiki；不需要執行程式或接觸正式站。

## 啟動前設定

在全新、專供本次測試的 Vault，先安裝 B3 的排程輸入。從本包的 `participant/brownfield/` 目錄執行下列命令，將 `V` 設為這次測試的 Vault 路徑：

```sh
pm-agent --vault "$V" vault init
python3 bootstrap_planning.py "$V"
pm-agent --vault "$V" pm plan
```

若已完成初始化，從第二行開始。腳本將專案代碼設為 BOOK-PRINT，套用基準日、三個迭代與開發／測試容量；其餘章程欄位依本卡填寫。原生 Sprint 1、2、3 分別對應 B3 的 A、B、C。此時只需確認報表可產生；尚無 PBI 時不會有工作指派。

## 交付任務

從空 Vault 初始化，先釐清現況與證據範圍，再以 Inbox 當中提供的新需求資料為依據，規劃預約單的變更。交付 BRD、PRD、原子需求、可驗收 Backlog、三點估算與交付安排。若有影響範圍或可行性的未知，向主持人確認；不要把預估日期當承諾。

請 Agent 在撰寫 PRD 與 Backlog 的同一階段，依據已確認的需求與驗收條件（AC），將測試案例（TC）草稿存入 Vault。每個案例應寫明前提、操作步驟與可觀察的預期結果，並連回對應的需求與 AC；一個案例可以涵蓋多項 AC。請 Agent 執行 `pm coverage` 核對已保存的連結，列出仍缺依據的項目。尚未具備的執行條件另列為待辦。
