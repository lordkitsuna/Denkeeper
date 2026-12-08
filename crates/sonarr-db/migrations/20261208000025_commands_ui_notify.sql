-- Live updates for command progress (the Settings > Import page shows its
-- import's report as it finishes; D29, D35): a `commands` notification on
-- the `sonarr_ui` channel per statement that adds or changes commands.
CREATE TRIGGER commands_ui_notify
    AFTER INSERT OR UPDATE ON commands
    FOR EACH STATEMENT EXECUTE FUNCTION ui_notify('commands');
