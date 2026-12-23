variable "region" {
  default = "eu"
}

resource "shop_cart" "main" {
  size = 1
  name = "main"
}

# the last one
output "keep" {
  value = 9
}
