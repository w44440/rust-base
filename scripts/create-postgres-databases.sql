-- 使用 PostgreSQL 管理员账号连接 postgres 数据库后执行。
-- 本脚本只供初始化使用；请让客户端启用遇错即停。
-- 对象已存在时会报错，不会修改或删除已有对象。
-- 从模板创建项目后，请先替换角色名、密码和数据库名。

CREATE ROLE test LOGIN PASSWORD 'test';
CREATE DATABASE app OWNER test;
CREATE DATABASE app_test OWNER test;
-- 切换到app_test，因为需要drop
ALTER SCHEMA public OWNER TO test;
