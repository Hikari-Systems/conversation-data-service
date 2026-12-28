-- Fixtures for conversation-data-service-migrations.yml.

-- ruleid: tag-value-in-migration
UPDATE thread SET app = 'app-a' WHERE app IS NULL;
-- ruleid: tag-value-in-migration
ALTER TABLE thread ADD COLUMN IF NOT EXISTS kind VARCHAR(50) DEFAULT 'chat';
-- ok: tag-value-in-migration
ALTER TABLE thread ADD COLUMN IF NOT EXISTS app VARCHAR(50);
