-- 使用管理员账号连接到 postgres 系统库执行本文件。
-- 只创建不存在的角色/数据库，不删除、不清空已有对象。
-- 如需修改角色名/密码，请直接修改下方 v_role / v_password 两个常量。

-- 1) 创建应用登录角色（不存在则创建；已存在仅补 LOGIN/CREATEDB，不重置密码）
DO $$
DECLARE
    v_role     text := 'qc';
    v_password text := 'qc';
BEGIN
    IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname = v_role) THEN
        EXECUTE format('CREATE ROLE %I LOGIN PASSWORD %L CREATEDB', v_role, v_password);
    ELSE
        EXECUTE format('ALTER ROLE %I LOGIN CREATEDB', v_role);
    END IF;
END
$$;

-- 2) 创建数据库 qc_go / qc_go_test（不存在才创建）
-- CREATE DATABASE 不能在事务块/DO 块中执行，因此通过 dblink 在独立连接里执行。
CREATE EXTENSION IF NOT EXISTS dblink;

SELECT dblink_exec(
           'dbname=postgres',
           format('CREATE DATABASE %I OWNER %I', 'qc_go', 'qc')
       )
WHERE NOT EXISTS (SELECT FROM pg_database WHERE datname = 'qc_go');

SELECT dblink_exec(
           'dbname=postgres',
           format('CREATE DATABASE %I OWNER %I', 'qc_go_test', 'qc')
       )
WHERE NOT EXISTS (SELECT FROM pg_database WHERE datname = 'qc_go_test');

-- PostgreSQL 默认 public schema 可能仍归 postgres 所有；测试需要能够重置
-- 自己的 schema，因此显式交给应用角色。
SELECT dblink_exec('dbname=qc_go', 'ALTER SCHEMA public OWNER TO qc');
SELECT dblink_exec('dbname=qc_go_test', 'ALTER SCHEMA public OWNER TO qc');
