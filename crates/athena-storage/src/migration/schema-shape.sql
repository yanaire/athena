-- Compare SQLite's resolved objects on this connection with those on a reference
-- connection. The schema name checks in inspect() separately exclude extra objects.
WITH tables AS (
    SELECT name, type, wr, strict FROM pragma_table_list
    WHERE schema='main' AND (name NOT GLOB 'sqlite_*' OR name='sqlite_sequence')
), shape(part) AS (
    SELECT json_array('table',name,type,wr,strict) FROM tables
    UNION ALL
    SELECT json_array('column',t.name,c.cid,c.name,c.type,c."notnull",c.pk,c.dflt_value,c.hidden)
    FROM tables t JOIN pragma_table_xinfo(t.name,'main') c
    UNION ALL
    SELECT json_array('index',t.name,i.origin,CASE WHEN i.origin='c' THEN i.name END,i."unique",i.partial,
        (SELECT json_group_array(json_array(x.name,x.cid,x.desc,upper(x.coll),x.key) ORDER BY x.seqno)
         FROM pragma_index_xinfo(i.name,'main') x))
    FROM tables t JOIN pragma_index_list(t.name,'main') i
    UNION ALL
    SELECT json_array('foreign key',t.name,f."table",f.on_update,f.on_delete,f.match,
        json_group_array(json_array(f."from",f."to") ORDER BY f.seq))
    FROM tables t JOIN pragma_foreign_key_list(t.name,'main') f
    GROUP BY t.name,f.id,f."table",f.on_update,f.on_delete,f.match
)
SELECT part FROM shape ORDER BY part COLLATE BINARY
