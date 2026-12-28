// The SQLite database the server reads in place of OpenCode's: a positional fixture launch names it
// in `OPENCODE_DB`, inside its private root.
import path from 'node:path'

export const Database=process.versions.bun?(await import('bun:sqlite')).Database:(await import('node:sqlite')).DatabaseSync

export function fixtureDatabase(root) {
  const file=path.join(root,'opencode.db')
  const db=new Database(file)
  // The Rust server can still be reading the last copy when the next delta arrives.
  db.exec(`PRAGMA journal_mode=WAL;
    PRAGMA synchronous=OFF;
    CREATE TABLE session_v2(id TEXT PRIMARY KEY,project_id TEXT NOT NULL,workspace_id TEXT,parent_id TEXT,title TEXT,
      directory TEXT NOT NULL,revert TEXT,metadata TEXT,time_created INTEGER NOT NULL,time_updated INTEGER NOT NULL,time_archived INTEGER);
    CREATE TABLE session_message(id TEXT NOT NULL,session_id TEXT NOT NULL,type TEXT NOT NULL,seq INTEGER NOT NULL,
      time_created INTEGER NOT NULL,time_updated INTEGER NOT NULL,data TEXT NOT NULL,PRIMARY KEY(session_id,id));
    CREATE UNIQUE INDEX session_message_session_seq_idx ON session_message(session_id,seq);
    CREATE TABLE space(space TEXT NOT NULL,key TEXT NOT NULL,value TEXT,revision INTEGER NOT NULL,PRIMARY KEY(space,key));`)
  const session=db.prepare('INSERT OR REPLACE INTO session_v2 VALUES(?,?,?,?,?,?,?,?,?,?,?)')
  const clear=db.prepare('DELETE FROM session_message WHERE session_id=?')
  const message=db.prepare('INSERT INTO session_message VALUES(?,?,?,?,?,?,?)')
  const space=db.prepare('INSERT OR REPLACE INTO space VALUES(?,?,?,?)')
  const seen=new Map()
  let revision=0
  return {
    file,
    // Copies a conversation when it changed. Its record gains the `time.updated` the server compares.
    sync(record,rows) {
      record.time.updated??=record.time.created
      const directory=record.location.directory
      const values=[record.id,record.projectID,record.location.workspaceID??null,record.parentID??null,record.title??'',
        process.platform==='win32'?directory.replaceAll('\\','/'):directory,
        record.revert?JSON.stringify(record.revert):null,record.metadata?JSON.stringify(record.metadata):null,
        record.time.created,record.time.updated,record.time.archived??null]
      const state=JSON.stringify([values,rows])
      if(seen.get(record.id)===state)return
      db.exec('BEGIN')
      try{
        session.run(...values)
        clear.run(record.id)
        rows.forEach(({id,type,...data},seq)=>{
          const created=data.time?.created??0
          message.run(id,record.id,type,seq,created,data.time?.completed??created,JSON.stringify(data))
        })
        db.exec('COMMIT')
      }catch(error){
        // SQLite can already have rolled back on an I/O error.
        try{db.exec('ROLLBACK')}catch{}
        throw error
      }
      seen.set(record.id,state)
    },
    // `POST /api/experimental/space/write`: how the server proves the file is its daemon's.
    write(raw) {
      return {spaces:JSON.parse(raw).changes.map(change=>{
        space.run(change.space,change.key,change.value,++revision)
        return {space:change.space,revision}
      })}
    },
    close() {
      // Bun keeps the file open, so Windows cannot remove it, until its statements are finalized.
      for(const statement of [session,clear,message,space])statement.finalize?.()
      db.close()
    },
  }
}
