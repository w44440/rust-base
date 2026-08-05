-- 使用 psql 连接到 postgres 系统库执行本文件。
-- 只创建不存在的数据库，不删除、不清空已有数据库。
-- 要求连接用户具备 CREATEDB 权限，并且 qc 角色已经存在。

SELECT format('CREATE DATABASE %I OWNER %I', 'qc_go', 'qc')
WHERE NOT EXISTS (
    SELECT FROM pg_database WHERE datname = 'qc_go'
)\gexec

SELECT format('CREATE DATABASE %I OWNER %I', 'qc_go_test', 'qc')
WHERE NOT EXISTS (
    SELECT FROM pg_database WHERE datname = 'qc_go_test'
)\gexec
