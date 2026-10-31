-- Work Items Table
CREATE TABLE IF NOT EXISTS work_items (
    id TEXT PRIMARY KEY NOT NULL,
    title TEXT NOT NULL,
    description TEXT NOT NULL,
    priority INTEGER NOT NULL DEFAULT 1, -- 0=Low, 1=Normal, 2=High, 3=Critical
    category INTEGER NOT NULL DEFAULT 0, -- 0=Feature, 1=Bug, 2=Research, 3=Refactor, 4=Documentation, 5=Infrastructure, 6=Performance, 7=Security
    metadata TEXT NOT NULL DEFAULT '{}',
    status INTEGER NOT NULL DEFAULT 0, -- 0=Pending, 1=Processing, 2=Completed, 3=Failed
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    error_message TEXT
);

CREATE INDEX IF NOT EXISTS idx_work_items_status ON work_items(status);
CREATE INDEX IF NOT EXISTS idx_work_items_priority ON work_items(priority DESC);
CREATE INDEX IF NOT EXISTS idx_work_items_created_at ON work_items(created_at);
CREATE INDEX IF NOT EXISTS idx_work_items_category ON work_items(category);