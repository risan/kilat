resource "aws_s3_bucket" "b" { bucket = "x-${var.name}" tags = { Name = "a" } count = length(var.list) }
