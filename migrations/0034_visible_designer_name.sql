-- Migration 0034: the survivor's name, stored in visible_designer.
--
-- GET /v1/designers/{id} finds the survivor of the requested id in
-- visible_designer (0031) and then its name in designer: two primary-key
-- probes, 3 blocks each. The name is the only column of designer the request
-- reads, so this migration stores it beside the survivor and the request is
-- one probe of visible_designer. For the Designers of 4, 24 and 30
-- Collections that is 6, 7 and 7 blocks instead of 9, 10 and 10.
--
-- Column visible_designer.survivor_name
--   Domain
--     display_name NOT NULL, 0002's domain of designer.name: the name of the
--     Designer survivor_id names.
--   Rules
--     survivor_name equals designer.name of the row survivor_id references, at
--     every moment a transaction can see. It is derived and so not normalised:
--     survivor_id determines survivor_name without being a key, and every
--     Designer merged into a survivor repeats the survivor's name. It repeats
--     it on purpose, so a Designer's detail reads one row for the survivor and
--     its name.
--   Maintenance
--     A BEFORE trigger fills the column of every row 0031's functions insert or
--     whose survivor_id they change, from designer, so 0031's statements are
--     unchanged. An AFTER trigger on designer rewrites the column of the rows
--     whose survivor is a Designer whose name changed, found by
--     visible_designer_survivor_id_idx: a rename writes one row for the
--     survivor and one for every Designer merged into it, 0032 already rewrites
--     the rows of every Image Collection of that Designer on a rename.
--
-- This migration adds one derived column. It changes no catalogue table, and
-- the key, the references and the rule of 0031 stay as they are.

ALTER TABLE visible_designer ADD COLUMN survivor_name display_name;

UPDATE visible_designer vd
   SET survivor_name = d.name
  FROM designer d
 WHERE d.id = vd.survivor_id;

ALTER TABLE visible_designer ALTER COLUMN survivor_name SET NOT NULL;

CREATE FUNCTION write_visible_designer_survivor_name() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  SELECT d.name INTO NEW.survivor_name
    FROM designer d
   WHERE d.id = NEW.survivor_id;
  RETURN NEW;
END
$$;

CREATE TRIGGER visible_designer_survivor_name
  BEFORE INSERT OR UPDATE OF survivor_id ON visible_designer
  FOR EACH ROW EXECUTE FUNCTION write_visible_designer_survivor_name();

CREATE FUNCTION rename_visible_designer_survivor() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  UPDATE visible_designer vd
     SET survivor_name = NEW.name
   WHERE vd.survivor_id = NEW.id;
  RETURN NULL;
END
$$;

CREATE TRIGGER visible_designer_designer_rename
  AFTER UPDATE OF name ON designer
  FOR EACH ROW
  WHEN (OLD.name IS DISTINCT FROM NEW.name)
  EXECUTE FUNCTION rename_visible_designer_survivor();
