variable "region" {
  default = "eu"
}

resource "shop_cart" "main" {
  size = 2
  name = "main"
}

variable "one" {}

# the last one
output "keep" {
  value = 9
}
