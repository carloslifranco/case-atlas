-- Roda uma vez, quando o Postgres sobe pela primeira vez.
-- O banco "crm" (dados do CRM) é criado pela variável POSTGRES_DB.
-- Este cria o banco que o OpenFGA usa para guardar o modelo e as tuplas de permissão.
CREATE DATABASE openfga;
