-- 使用管理员账号连接到 postgres 系统库执行本文件。
-- 只创建不存在的角色/数据库，不删除、不清空已有对象。
-- 可通过 psql -v APP_ROLE=qc -v APP_PASSWORD=qc 覆盖默认值。
\if :{?APP_ROLE}
\else
\set APP_ROLE qc
\endif
\if :{?APP_PASSWORD}
\else
\set APP_PASSWORD qc
\endif

-- 首次安装时创建应用登录角色；已有角色只补 LOGIN/CREATEDB，不重置其密码。
SELECT format(
    'CREATE ROLE %I LOGIN PASSWORD %L CREATEDB',
    :'APP_ROLE', :'APP_PASSWORD'
)
WHERE NOT EXISTS (
    SELECT FROM pg_roles WHERE rolname = :'APP_ROLE'
)\gexec

SELECT format('ALTER ROLE %I LOGIN CREATEDB', :'APP_ROLE')\gexec

SELECT format('CREATE DATABASE %I OWNER %I', 'qc_go', :'APP_ROLE')
WHERE NOT EXISTS (
    SELECT FROM pg_database WHERE datname = 'qc_go'
)\gexec

SELECT format('CREATE DATABASE %I OWNER %I', 'qc_go_test', :'APP_ROLE')
WHERE NOT EXISTS (
    SELECT FROM pg_database WHERE datname = 'qc_go_test'
)\gexec
