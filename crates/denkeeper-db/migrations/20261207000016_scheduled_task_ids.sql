-- API v5's `TaskResource` names tasks by an integer id.
ALTER TABLE scheduled_tasks
    ADD COLUMN id integer GENERATED ALWAYS AS IDENTITY UNIQUE;
