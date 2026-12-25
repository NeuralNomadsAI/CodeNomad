/** An in-memory SQLite database behind the same query builder the server uses for Postgres. */
import { Database } from "bun:sqlite"
import { Kysely, SqliteDialect } from "kysely"

export function sqliteDb() {
  const sqlite = new Database(":memory:")
  const bind = (params: readonly unknown[]) => params.map((p) => (p instanceof Date ? p.toISOString() : p)) as any[]
  const db = new Kysely<any>({
    dialect: new SqliteDialect({
      database: {
        close: () => {},
        prepare: (sql: string) => {
          const statement = sqlite.prepare(sql)
          return {
            reader: /^select/i.test(sql),
            all: (params: readonly unknown[]) => statement.all(...bind(params)),
            run: (params: readonly unknown[]) => statement.run(...bind(params)),
          }
        },
      } as any,
    }),
  })
  return { sqlite, db }
}
