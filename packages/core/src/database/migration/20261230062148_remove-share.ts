import type { DatabaseMigration } from "../migration.js"

const migration: DatabaseMigration.Migration = {
  id: "20261230062148_remove-share",
  statements: [`ALTER TABLE \`session_v2\` DROP COLUMN \`share_url\`;`],
}

export default migration
